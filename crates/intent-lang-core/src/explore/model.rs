//! A configuration and the requirements it refers to, compiled for search.

use std::collections::{BTreeMap, BTreeSet};

use intent_lang_syntax::ast::*;

use super::config::{Channel as ChannelConfig, Config, InFlight, Literal};
use super::eval::{compile, Code, Env, Slots, Ty, Value};
use crate::analysis::expr_to_text;
use crate::condition::rewrite;
use crate::program::declared_variant;
use crate::vcgen::{intent_frame, invariant_assumption, invariant_goal};

/// Something the search cannot execute, or a mistake in the configuration.
pub type Unsupported = String;

/// A field of a flattened type.
#[derive(Debug, Clone)]
pub struct Leaf {
    /// `lastSeq`, or `door.lock` in a nested struct.
    pub path: String,
    pub ty: Ty,
    /// `Device.lastSeq`: the key of `[domains]`.
    pub declared: String,
}

pub struct Object {
    pub name: String,
    pub ty: String,
    /// Where its leaves start in a state's values.
    pub base: usize,
}

/// What a parameter of an operation stands for in one use of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fill {
    Object(usize),
    /// The message being delivered.
    Incoming,
    /// The message the operation sends.
    Outgoing,
    Input,
}

pub struct Param {
    pub name: String,
    /// First of its slots.
    pub base: usize,
    pub leaves: Vec<Leaf>,
}

pub struct Operation {
    pub name: String,
    pub params: Vec<Param>,
    pub leaves: Vec<Leaf>,
    /// (clause ID, condition, `else reject`)
    pub requires: Vec<(String, Code, bool)>,
    pub ensures: Vec<Code>,
    pub invariants: Vec<(String, String, Code)>,
    /// Per slot: may the operation change it?
    pub frame: Vec<bool>,
    /// Per slot: does a clause read its value before the operation?
    pub reads: Vec<bool>,
    pub sends: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Index of its use counter.
    Action(usize),
    Deliver(usize),
    Reconnect(usize),
}

/// One way to run an operation: which objects its parameters are.
pub struct Instance {
    pub operation: usize,
    pub role: Role,
    pub fills: Vec<Fill>,
    /// Choices for its inputs, as values per input slot.
    pub inputs: Vec<Vec<(usize, Value)>>,
    pub route: Option<Code>,
}

pub struct Channel {
    pub name: String,
    pub message: Vec<Leaf>,
    pub capacity: usize,
    pub reorder: bool,
    pub duplicates: usize,
    pub drops: usize,
    pub disconnects: usize,
    pub lose: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    Always,
    Quiescent,
}

pub struct Property {
    /// `<Safety>/invariant[i]`.
    pub id: String,
    pub text: String,
    pub scope: Scope,
    /// Relates the states before and after a step.
    pub relation: bool,
    /// (parameter, object) and the check over the values of all objects.
    pub instances: Vec<(BTreeMap<String, String>, Code)>,
}

pub struct Model {
    pub objects: Vec<Object>,
    /// Leaves of every object in the order of a state's values.
    pub leaves: Vec<(String, Leaf)>,
    pub initial: Vec<Value>,
    pub operations: Vec<Operation>,
    pub instances: Vec<Instance>,
    /// `max` of each action.
    pub action_limits: Vec<(String, Option<usize>)>,
    pub channels: Vec<Channel>,
    pub properties: Vec<Property>,
    pub domains: BTreeMap<String, Vec<Value>>,
    enums: BTreeMap<String, Vec<String>>,
    /// Intents of the file the configuration does not use.
    pub not_modeled: Vec<String>,
}

struct Types<'a> {
    structs: BTreeMap<&'a str, &'a TypeDecl>,
    enums: BTreeMap<String, Vec<String>>,
}

impl Types<'_> {
    fn leaves(&self, ty: &TypeExpr) -> Result<Vec<Leaf>, Unsupported> {
        let mut out = Vec::new();
        self.collect(ty, "", "", &mut Vec::new(), &mut out)?;
        Ok(out)
    }

    fn collect(
        &self,
        ty: &TypeExpr,
        path: &str,
        declared: &str,
        open: &mut Vec<String>,
        out: &mut Vec<Leaf>,
    ) -> Result<(), Unsupported> {
        let mut leaf = |ty| {
            out.push(Leaf {
                path: path.to_string(),
                ty,
                declared: declared.to_string(),
            });
            Ok(())
        };
        let TypeExpr::Named(name) = ty else {
            return Err(format!("the type `{ty}` of `{declared}`"));
        };
        match name.as_str() {
            "Int" => return leaf(Ty::Int),
            "Bool" => return leaf(Ty::Bool),
            "String" => return leaf(Ty::Text),
            _ if self.enums.contains_key(name) => return leaf(Ty::Enum(name.clone())),
            _ => {}
        }
        let Some(t) = self.structs.get(name.as_str()) else {
            return Err(format!("the unknown type `{name}`"));
        };
        if open.contains(name) {
            return Err(format!("the recursive type `{name}`"));
        }
        open.push(name.clone());
        for f in &t.fields {
            let inner = if path.is_empty() {
                f.name.clone()
            } else {
                format!("{path}.{}", f.name)
            };
            self.collect(&f.ty, &inner, &format!("{name}.{}", f.name), open, out)?;
        }
        open.pop();
        Ok(())
    }

    fn is_variant(&self, name: &str) -> bool {
        self.enums.values().any(|vs| vs.iter().any(|v| v == name))
    }

    fn value(&self, literal: &Literal, leaf: &Leaf, what: &str) -> Result<Value, Unsupported> {
        let wrong = |expected: &str| Err(format!("{what}: expected {expected}"));
        match (&leaf.ty, literal) {
            (Ty::Bool, Literal::Bool(b)) => Ok(Value::Bool(*b)),
            (Ty::Int, Literal::Int(n)) => Ok(Value::Int(*n)),
            (Ty::Text, Literal::Text(t)) => Ok(Value::Text(t.clone())),
            (Ty::Enum(e), Literal::Text(t)) => {
                match self.enums[e].iter().find(|v| declared_variant(e, v) == t) {
                    Some(v) => Ok(Value::Variant(v.clone())),
                    None => wrong(&format!("a value of `{e}`, found \"{t}\"")),
                }
            }
            (Ty::Bool, _) => wrong("true or false"),
            (Ty::Int, _) => wrong("an integer"),
            (Ty::Text, _) => wrong("a string"),
            (Ty::Enum(e), _) => wrong(&format!("a value of `{e}` in quotes")),
        }
    }
}

/// The literal at a dotted path of nested tables.
fn field<'l>(init: &'l BTreeMap<String, Literal>, path: &str) -> Option<&'l Literal> {
    match path.split_once('.') {
        None => init.get(path),
        Some((head, rest)) => match init.get(head)? {
            Literal::Fields(inner) => field(inner, rest),
            _ => None,
        },
    }
}

fn check_fields(
    init: &BTreeMap<String, Literal>,
    leaves: &[Leaf],
    prefix: &str,
    what: &str,
) -> Result<(), Unsupported> {
    for (k, v) in init {
        let path = format!("{prefix}{k}");
        match v {
            Literal::Fields(inner) => check_fields(inner, leaves, &format!("{path}."), what)?,
            _ if leaves.iter().any(|l| l.path == path) => {}
            _ => return Err(format!("{what}: there is no field `{path}`")),
        }
    }
    Ok(())
}

/// Objects, and every leaf with the name of its object.
type Layout = (Vec<Object>, Vec<(String, Leaf)>);

impl<'a> Types<'a> {
    fn new(prog: &'a Program) -> Self {
        let mut types = Types {
            structs: BTreeMap::new(),
            enums: BTreeMap::new(),
        };
        for d in &prog.declarations {
            match &d.node {
                Declaration::Type(t) => {
                    types.structs.insert(&t.name, t);
                }
                Declaration::Enum(e) => {
                    types.enums.insert(e.name.clone(), e.variants.clone());
                }
                _ => {}
            }
        }
        types
    }

    /// Objects laid out one after the other, with their leaves.
    fn layout(
        &self,
        objects: impl Iterator<Item = (String, String)>,
    ) -> Result<Layout, Unsupported> {
        let mut out = Vec::new();
        let mut leaves = Vec::new();
        for (name, ty) in objects {
            let own = self.leaves(&TypeExpr::Named(ty.clone()))?;
            out.push(Object {
                name: name.clone(),
                ty,
                base: leaves.len(),
            });
            leaves.extend(own.into_iter().map(|l| (name.clone(), l)));
        }
        Ok((out, leaves))
    }

    /// A value as [`Model::show`] writes it.
    fn read(&self, text: &str, leaf: &Leaf) -> Option<Value> {
        let literal = match &leaf.ty {
            Ty::Bool => Literal::Bool(text.parse().ok()?),
            Ty::Int => Literal::Int(text.parse().ok()?),
            Ty::Text => Literal::Text(text.strip_prefix('"')?.strip_suffix('"')?.to_string()),
            Ty::Enum(_) => Literal::Text(text.to_string()),
        };
        self.value(&literal, leaf, "").ok()
    }
}

/// A safety rule over named objects, for values that were observed.
pub struct Rule<'a> {
    types: Types<'a>,
    leaves: Vec<(String, Leaf)>,
    code: Code,
}

impl<'a> Rule<'a> {
    pub fn new(
        prog: &'a Program,
        objects: &BTreeMap<String, String>,
        id: &str,
        binding: &BTreeMap<String, String>,
    ) -> Result<Self, Unsupported> {
        let types = Types::new(prog);
        let (objects, leaves) =
            types.layout(objects.iter().map(|(n, t)| (n.clone(), t.clone())))?;
        let name = id.split('/').next().unwrap_or(id);
        let safety = prog.declarations.iter().find_map(|d| match &d.node {
            Declaration::Safety(s) if s.name == name => Some(s),
            _ => None,
        });
        let safety = safety.ok_or_else(|| format!("no safety `{name}` in the requirements"))?;
        let code = property(safety, Scope::Always, &objects, &leaves, &types)?
            .into_iter()
            .find(|p| p.id == id)
            .and_then(|p| p.instances.into_iter().find(|(b, _)| b == binding))
            .map(|(_, code)| code)
            .ok_or_else(|| format!("`{id}` does not apply to these objects"))?;
        Ok(Rule {
            types,
            leaves,
            code,
        })
    }

    pub fn holds(
        &self,
        before: &BTreeMap<String, String>,
        after: &BTreeMap<String, String>,
    ) -> Result<bool, Unsupported> {
        let mut reads = vec![false; self.leaves.len()];
        mark_all(&self.code, &mut reads);
        let relation = mentions_post(&self.code);
        let values = |observed: &BTreeMap<String, String>| {
            let mut out = Vec::new();
            for ((object, leaf), read) in self.leaves.iter().zip(&reads) {
                let path = join(object, &leaf.path);
                let value = observed.get(&path).map(|t| (t, self.types.read(t, leaf)));
                out.push(match value {
                    Some((_, Some(v))) => v,
                    _ if !read => placeholder(&leaf.ty, &self.types.enums),
                    Some((t, None)) => {
                        return Err(format!(
                            "`{path}` was observed as {t}, which is no value of its type"
                        ))
                    }
                    None => {
                        return Err(format!(
                            "the rule needs `{path}`, which the binding cannot read"
                        ))
                    }
                });
            }
            Ok(out)
        };
        let now = values(after)?;
        let post: Vec<Option<Value>> = now.iter().cloned().map(Some).collect();
        let pre = if relation { values(before)? } else { now };
        self.code.holds(&Env {
            pre: &pre,
            post: &post,
        })
    }
}

impl Model {
    /// `without`: clause IDs left out of the operations.
    pub fn new(prog: &Program, config: &Config, without: &[String]) -> Result<Self, Unsupported> {
        let types = Types::new(prog);
        let mut intents: BTreeMap<&str, &IntentDecl> = BTreeMap::new();
        let mut safeties: BTreeMap<&str, &SafetyDecl> = BTreeMap::new();
        for d in &prog.declarations {
            match &d.node {
                Declaration::Intent(i) => {
                    intents.insert(&i.name, i);
                }
                Declaration::Safety(s) => {
                    safeties.insert(&s.name, s);
                }
                _ => {}
            }
        }

        let configured = config.objects.iter();
        let (objects, leaves) =
            types.layout(configured.map(|(name, o)| (name.clone(), o.ty.clone())))?;
        for (name, o) in &config.objects {
            let own = types.leaves(&TypeExpr::Named(o.ty.clone()))?;
            check_fields(&o.init, &own, "", &format!("objects.{name}"))?;
        }
        let mut initial = Vec::new();
        for (name, l) in &leaves {
            let what = format!("objects.{name}");
            let Some(literal) = field(&config.objects[name].init, &l.path) else {
                return Err(format!("{what}: init does not give `{}`", l.path));
            };
            initial.push(types.value(literal, l, &format!("{what}.{}", l.path))?);
        }

        let mut channels = Vec::new();
        for (name, c) in &config.channels {
            channels.push(Channel {
                name: name.clone(),
                message: types.leaves(&TypeExpr::Named(c.message.clone()))?,
                capacity: c.capacity,
                reorder: c.reorder,
                duplicates: c.duplicates,
                drops: c.drops,
                disconnects: c.disconnects,
                lose: c.in_flight == InFlight::Lose,
            });
        }

        let mut builder = Builder {
            types: &types,
            config,
            without,
            objects: &objects,
            operations: Vec::new(),
            instances: Vec::new(),
        };
        let intent = |name: &str| {
            let found = intents.get(name).copied();
            found.ok_or_else(|| format!("no intent `{name}` in the requirements"))
        };
        let mut action_limits = Vec::new();
        for (name, a) in &config.actions {
            let role = Role::Action(action_limits.len());
            action_limits.push((name.clone(), a.max));
            builder.add(intent(name)?, role, None)?;
        }
        for (k, c) in config.channels.values().enumerate() {
            for (op, param) in &c.deliver {
                builder.add(intent(op)?, Role::Deliver(k), Some((param, c)))?;
            }
            for op in &c.on_reconnect {
                builder.add(intent(op)?, Role::Reconnect(k), None)?;
            }
            for op in c.send.keys() {
                if !builder.operations.iter().any(|o| o.name == *op) {
                    return Err(format!(
                        "`{op}` sends to a channel, but nothing starts it: add it to actions, \
                         deliver or on_reconnect"
                    ));
                }
            }
        }
        let (operations, instances) = (builder.operations, builder.instances);
        for id in without {
            let owner = id.split('/').next().unwrap_or(id);
            let exists = intents
                .get(owner)
                .is_some_and(|i| clause_ids(i).contains(id));
            if !exists || !operations.iter().any(|o| o.name == owner) {
                return Err(format!("no operation of the model has a clause `{id}`"));
            }
        }

        let mut properties = Vec::new();
        for (names, scope) in [
            (&config.properties.always, Scope::Always),
            (&config.properties.quiescent, Scope::Quiescent),
        ] {
            for name in names {
                let Some(s) = safeties.get(name.as_str()) else {
                    return Err(format!("no safety `{name}` in the requirements"));
                };
                properties.extend(property(s, scope, &objects, &leaves, &types)?);
            }
        }

        let mut domains = BTreeMap::new();
        for (key, values) in &config.domains {
            let what = format!("domains.\"{key}\"");
            let leaf = key.split_once('.').and_then(|(ty, f)| {
                let all = types.leaves(&TypeExpr::Named(ty.to_string())).ok()?;
                all.into_iter().find(|l| l.path == f)
            });
            let Some(leaf) = leaf else {
                return Err(format!("{what}: no such field"));
            };
            let values: Result<Vec<Value>, _> = values
                .iter()
                .map(|v| types.value(v, &leaf, &what))
                .collect();
            domains.insert(key.clone(), values?);
        }
        let used: BTreeSet<&str> = operations.iter().map(|o| o.name.as_str()).collect();
        Ok(Model {
            not_modeled: intents
                .keys()
                .filter(|n| !used.contains(*n))
                .map(|n| n.to_string())
                .collect(),
            objects,
            leaves,
            initial,
            operations,
            instances,
            action_limits,
            channels,
            properties,
            domains,
            enums: types.enums,
        })
    }

    /// Values of a field no `ensure` decides.
    pub fn domain(&self, leaf: &Leaf) -> Option<Vec<Value>> {
        if let Some(d) = self.domains.get(&leaf.declared) {
            return Some(d.clone());
        }
        all_values(&leaf.ty, &self.enums)
    }

    pub fn show(&self, v: &Value) -> String {
        match v {
            Value::Bool(b) => b.to_string(),
            Value::Int(n) => n.to_string(),
            Value::Text(t) => format!("\"{t}\""),
            Value::Variant(v) => {
                let owner = self.enums.iter().find(|(_, vs)| vs.contains(v));
                owner
                    .map_or(v.as_str(), |(e, _)| declared_variant(e, v))
                    .to_string()
            }
        }
    }
}

fn all_values(ty: &Ty, enums: &BTreeMap<String, Vec<String>>) -> Option<Vec<Value>> {
    match ty {
        Ty::Bool => Some(vec![Value::Bool(false), Value::Bool(true)]),
        Ty::Enum(e) => Some(enums[e].iter().cloned().map(Value::Variant).collect()),
        Ty::Int | Ty::Text => None,
    }
}

fn clause_ids(i: &IntentDecl) -> Vec<String> {
    let mut counters: BTreeMap<&str, usize> = BTreeMap::new();
    i.clauses
        .iter()
        .map(|c| {
            let n = counters.entry(c.node.kind.keyword()).or_default();
            *n += 1;
            c.node.stable_id(&i.name, *n - 1)
        })
        .collect()
}

struct Builder<'a> {
    types: &'a Types<'a>,
    config: &'a Config,
    without: &'a [String],
    objects: &'a [Object],
    operations: Vec<Operation>,
    instances: Vec<Instance>,
}

/// At most this many input combinations per use of an operation.
const MAX_INPUTS: usize = 4096;

impl Builder<'_> {
    fn operation(&mut self, i: &IntentDecl) -> Result<usize, Unsupported> {
        if let Some(k) = self.operations.iter().position(|o| o.name == i.name) {
            return Ok(k);
        }
        let cannot = |id: &str, why: String| format!("`{id}` cannot be executed: {why}");
        let mut params = Vec::new();
        let mut leaves: Vec<Leaf> = Vec::new();
        let mut slots = Slots::new();
        for p in &i.params {
            let own = self
                .types
                .leaves(&p.ty)
                .map_err(|why| cannot(&i.name, format!("parameter `{}` has {why}", p.name)))?;
            params.push(Param {
                name: p.name.clone(),
                base: leaves.len(),
                leaves: own.clone(),
            });
            for l in own {
                slots.insert(join(&p.name, &l.path), leaves.len());
                leaves.push(l);
            }
        }
        let is_variant = |n: &str| self.types.is_variant(n);
        let frame = intent_frame(i);
        let mut op = Operation {
            name: i.name.clone(),
            params,
            frame: vec![false; leaves.len()],
            reads: vec![false; leaves.len()],
            leaves,
            requires: Vec::new(),
            ensures: Vec::new(),
            invariants: Vec::new(),
            sends: None,
        };
        for (path, slot) in &slots {
            op.frame[*slot] = match &frame {
                None => {
                    return Err(cannot(
                        &i.name,
                        "`modifies *` does not say what changes".to_string(),
                    ))
                }
                Some(f) => f
                    .iter()
                    .any(|m| m == path || path.starts_with(&format!("{m}."))),
            };
        }
        for (c, id) in i.clauses.iter().zip(clause_ids(i)) {
            if self.without.contains(&id) {
                continue;
            }
            let e = &c.node.expr;
            let build = |e: &Spanned<Expr>| {
                compile(e, &slots, &is_variant).map_err(|why| cannot(&id, format!("it uses {why}")))
            };
            let code = match c.node.kind {
                ClauseKind::Invariant => build(&invariant_goal(e))?,
                _ => build(e)?,
            };
            mark_reads(&code, &mut op.reads);
            match c.node.kind {
                ClauseKind::Require => op.requires.push((id, code, c.node.else_reject)),
                ClauseKind::Ensure => op.ensures.push(code),
                ClauseKind::Invariant => op.invariants.push((id, expr_to_text(e), code)),
            }
        }
        for (k, (name, c)) in self.config.channels.iter().enumerate() {
            let Some(param) = c.send.get(&i.name) else {
                continue;
            };
            if op.sends.is_some() {
                return Err(cannot(&i.name, "it sends to two channels".to_string()));
            }
            let n = self.message_param(i, param, c, &format!("channels.{name}.send"))?;
            let p = &op.params[n];
            if let Some(l) = p
                .leaves
                .iter()
                .enumerate()
                .find(|(k, _)| !op.frame[p.base + k])
            {
                return Err(cannot(
                    &i.name,
                    format!("it sends `{param}` without setting `{}`", l.1.path),
                ));
            }
            op.sends = Some((k, n));
        }
        self.operations.push(op);
        Ok(self.operations.len() - 1)
    }

    fn message_param(
        &self,
        i: &IntentDecl,
        param: &str,
        c: &ChannelConfig,
        what: &str,
    ) -> Result<usize, Unsupported> {
        let wanted = TypeExpr::Named(c.message.clone());
        i.params
            .iter()
            .position(|p| p.name == param && p.ty == wanted)
            .ok_or_else(|| {
                format!(
                    "{what}: `{}` has no parameter `{param}: {}`",
                    i.name, c.message
                )
            })
    }

    fn add(
        &mut self,
        i: &IntentDecl,
        role: Role,
        incoming: Option<(&String, &ChannelConfig)>,
    ) -> Result<(), Unsupported> {
        let operation = self.operation(i)?;
        let default = super::config::Action::default();
        let action = match role {
            Role::Action(_) => &self.config.actions[&i.name],
            _ => &default,
        };
        let incoming_param = match incoming {
            Some((param, c)) => Some(self.message_param(i, param, c, "deliver")?),
            None => None,
        };
        for name in action.objects.keys() {
            if !i.params.iter().any(|p| p.name == *name) {
                return Err(format!("actions.{}: no parameter `{name}`", i.name));
            }
        }
        let outgoing = self.operations[operation].sends.map(|(_, p)| p);
        let mut fills: Vec<Vec<Fill>> = vec![Vec::new()];
        for (n, p) in i.params.iter().enumerate() {
            let mut choices: Vec<Fill> = Vec::new();
            if incoming_param == Some(n) {
                choices.push(Fill::Incoming);
            } else if outgoing == Some(n) {
                choices.push(Fill::Outgoing);
            } else {
                let allowed = action.objects.get(&p.name);
                for name in allowed.into_iter().flatten() {
                    if !self.objects.iter().any(|o| o.name == *name) {
                        return Err(format!("actions.{}: no object `{name}`", i.name));
                    }
                }
                let of_type = |o: &&(usize, &Object)| {
                    TypeExpr::Named(o.1.ty.clone()) == p.ty
                        && allowed.is_none_or(|a| a.contains(&o.1.name))
                };
                let all: Vec<(usize, &Object)> = self.objects.iter().enumerate().collect();
                choices.extend(all.iter().filter(of_type).map(|(k, _)| Fill::Object(*k)));
                if choices.is_empty() {
                    choices.push(Fill::Input);
                }
            }
            fills = fills
                .into_iter()
                .flat_map(|f| {
                    choices.iter().filter_map(move |c| {
                        // Two parameters are two objects.
                        if matches!(c, Fill::Object(_)) && f.contains(c) {
                            return None;
                        }
                        let mut f = f.clone();
                        f.push(c.clone());
                        Some(f)
                    })
                })
                .collect();
        }
        let route = match incoming.and_then(|(_, c)| c.route.as_ref()) {
            Some(text) => Some(self.route(&self.operations[operation], text)?),
            None => None,
        };
        for f in fills {
            let op = &self.operations[operation];
            let inputs = self.inputs(op, &f, &action.inputs)?;
            self.instances.push(Instance {
                operation,
                role,
                fills: f,
                inputs,
                route: route.clone(),
            });
        }
        Ok(())
    }

    fn route(&self, op: &Operation, text: &str) -> Result<Code, Unsupported> {
        let e = intent_lang_syntax::parser::Parser::new(text)
            .and_then(|mut p| p.parse_expr())
            .map_err(|e| format!("route `{text}`: {}", e.message))?;
        let slots: Slots = op
            .params
            .iter()
            .flat_map(|p| {
                let paths = p.leaves.iter().enumerate();
                paths.map(|(k, l)| (join(&p.name, &l.path), p.base + k))
            })
            .collect();
        compile(&e, &slots, &|n| self.types.is_variant(n))
            .map_err(|why| format!("route `{text}`: {why}"))
    }

    fn inputs(
        &self,
        op: &Operation,
        fills: &[Fill],
        given: &BTreeMap<String, Vec<Literal>>,
    ) -> Result<Vec<Vec<(usize, Value)>>, Unsupported> {
        let mut out: Vec<Vec<(usize, Value)>> = vec![Vec::new()];
        let mut known = BTreeSet::new();
        for (p, fill) in op.params.iter().zip(fills) {
            if matches!(fill, Fill::Object(_) | Fill::Incoming) {
                continue;
            }
            for (k, l) in p.leaves.iter().enumerate() {
                let slot = p.base + k;
                let path = join(&p.name, &l.path);
                let what = format!("actions.{}.inputs.\"{path}\"", op.name);
                known.insert(path.clone());
                let values = match given.get(&path) {
                    Some(vs) => vs
                        .iter()
                        .map(|v| self.types.value(v, l, &what))
                        .collect::<Result<Vec<_>, _>>()?,
                    // Never read: any value will do, and it is not shown.
                    None if !op.reads[slot] => vec![placeholder(&l.ty, &self.types.enums)],
                    None => all_values(&l.ty, &self.types.enums).ok_or_else(|| {
                        format!("{what} is needed: the operation reads `{path}`, and it has no finite set of values")
                    })?,
                };
                out = out
                    .into_iter()
                    .flat_map(|o| {
                        values.iter().map(move |v| {
                            let mut o = o.clone();
                            o.push((slot, v.clone()));
                            o
                        })
                    })
                    .collect();
                if out.len() > MAX_INPUTS {
                    return Err(format!(
                        "`{}` has more than {MAX_INPUTS} combinations of inputs",
                        op.name
                    ));
                }
            }
        }
        if let Some(k) = given.keys().find(|k| !known.contains(*k)) {
            return Err(format!("actions.{}.inputs: no input `{k}`", op.name));
        }
        Ok(out)
    }
}

fn placeholder(ty: &Ty, enums: &BTreeMap<String, Vec<String>>) -> Value {
    match ty {
        Ty::Bool => Value::Bool(false),
        Ty::Int => Value::Int(0),
        Ty::Text => Value::Text(String::new()),
        Ty::Enum(e) => Value::Variant(enums[e].first().cloned().unwrap_or_default()),
    }
}

pub fn join(root: &str, path: &str) -> String {
    if path.is_empty() {
        root.to_string()
    } else {
        format!("{root}.{path}")
    }
}

fn mentions_post(c: &Code) -> bool {
    match c {
        Code::Post(_) => true,
        Code::Const(_) | Code::Pre(_) => false,
        Code::Not(x) | Code::Neg(x) => mentions_post(x),
        Code::Bin(l, _, r) => mentions_post(l) || mentions_post(r),
        Code::Ite(a, b, c) => mentions_post(a) || mentions_post(b) || mentions_post(c),
    }
}

/// Slots read before or after.
fn mark_all(c: &Code, reads: &mut [bool]) {
    if let Code::Post(s) = c {
        reads[*s] = true;
    }
    mark_reads(c, reads);
    match c {
        Code::Not(x) | Code::Neg(x) => mark_all(x, reads),
        Code::Bin(l, _, r) => {
            mark_all(l, reads);
            mark_all(r, reads);
        }
        Code::Ite(a, b, c) => [a, b, c].into_iter().for_each(|x| mark_all(x, reads)),
        Code::Pre(_) | Code::Post(_) | Code::Const(_) => {}
    }
}

fn mark_reads(c: &Code, reads: &mut [bool]) {
    match c {
        Code::Pre(s) => reads[*s] = true,
        Code::Const(_) | Code::Post(_) => {}
        Code::Not(x) | Code::Neg(x) => mark_reads(x, reads),
        Code::Bin(l, _, r) => {
            mark_reads(l, reads);
            mark_reads(r, reads);
        }
        Code::Ite(a, b, c) => {
            for x in [a, b, c] {
                mark_reads(x, reads);
            }
        }
    }
}

fn property(
    s: &SafetyDecl,
    scope: Scope,
    objects: &[Object],
    leaves: &[(String, Leaf)],
    types: &Types,
) -> Result<Vec<Property>, Unsupported> {
    let mut bindings: Vec<BTreeMap<String, String>> = vec![BTreeMap::new()];
    for p in &s.params {
        let of_type: Vec<&Object> = objects
            .iter()
            .filter(|o| TypeExpr::Named(o.ty.clone()) == p.ty)
            .collect();
        bindings = bindings
            .into_iter()
            .flat_map(|b| {
                of_type
                    .iter()
                    .filter(|o| !b.values().any(|v| *v == o.name))
                    .map(|o| {
                        let mut b = b.clone();
                        b.insert(p.name.clone(), o.name.clone());
                        b
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    if bindings.is_empty() {
        return Err(format!(
            "safety `{}` speaks about objects the model does not have",
            s.name
        ));
    }
    let slots: Slots = leaves
        .iter()
        .enumerate()
        .map(|(k, (o, l))| (join(o, &l.path), k))
        .collect();
    let mut out = Vec::new();
    for (n, e) in s.invariants.iter().enumerate() {
        let id = format!("{}/invariant[{n}]", s.name);
        let on_one_state = invariant_assumption(e);
        let relation = on_one_state.is_none();
        if relation && scope == Scope::Quiescent {
            return Err(format!(
                "`{id}` relates two states, so it can only be checked `always`"
            ));
        }
        let checked = on_one_state.unwrap_or_else(|| e.clone());
        let mut instances = Vec::new();
        for b in &bindings {
            let renamed = rewrite(&checked, &|node| match node {
                Expr::Ident(p) => b
                    .get(p)
                    .map(|o| Spanned::new(Expr::Ident(o.clone()), e.span.clone())),
                _ => None,
            });
            let code = compile(&renamed, &slots, &|v| types.is_variant(v))
                .map_err(|why| format!("`{id}` cannot be evaluated: it uses {why}"))?;
            instances.push((b.clone(), code));
        }
        out.push(Property {
            id,
            text: expr_to_text(e),
            scope,
            relation,
            instances,
        });
    }
    Ok(out)
}

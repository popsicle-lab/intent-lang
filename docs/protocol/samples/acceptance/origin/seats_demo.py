"""被测系统：订座。SEATS_DEMO 选哪里出错，不设置时是正确的实现。

行为不对（测试能观察到，子句应为 failed / violated）：
  noop      什么也不做：实现还没写时的占位
  wrong     多扣一个座位
  accepts   停售的场次照样卖
  refuses   什么请求都拒绝
  half      拒绝了，但座位已经扣掉
测试自己出错（什么也没观察到，子句应为 blocked / errored）：
  setup     夹具起不来
  construct 造初始数据漏了一个字段
  read      操作之前的状态读不出来
  call      操作崩溃
  other     操作抛出没有声明为拒绝的错误
  blind     操作之后的状态读不出来
  teardown  夹具收不了尾
"""

import os

MODE = os.environ.get("SEATS_DEMO", "")


class Refused(Exception):
    """请求被拒绝。"""


class Desk:
    def __init__(self):
        self.reserved = False
        if MODE == "setup":
            raise ConnectionError("the seat database is not running")

    def show(self, **fields):
        if MODE == "construct":
            del fields["sold"]
        return {"open": fields["open"], "free": fields["free"], "sold": fields["sold"]}

    def read(self, show, field):
        if MODE == ("blind" if self.reserved else "read"):
            raise LookupError(f"no column `{field}`")
        return show[field]

    def reserve(self, show, n):
        self.reserved = True
        if MODE == "noop":
            return
        if MODE == "call":
            raise NotImplementedError("reserve")
        if MODE == "other":
            raise TimeoutError("the seat database did not answer")
        allowed = (show["open"] or MODE == "accepts") and 0 < n <= show["free"]
        if MODE == "refuses" or not allowed:
            if MODE == "half":
                show["free"] -= 1
            raise Refused("not for sale")
        show["free"] -= n + 1 if MODE == "wrong" else n
        show["sold"] += n

    def close(self):
        if MODE == "teardown":
            raise OSError("the seat database is still busy")

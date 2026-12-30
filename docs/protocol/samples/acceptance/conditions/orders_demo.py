class Order:
    def __init__(self, paid, shipped, vip, items, cancelled):
        self.paid, self.shipped, self.vip = paid, shipped, vip
        self.items, self.cancelled = items, cancelled


def cancel(o):
    o.cancelled = not (o.paid and o.shipped)

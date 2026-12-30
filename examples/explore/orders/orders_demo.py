"""System under test of the order example, see orders.intent.

ORDERS_DEMO_BUGGY=1 injects a defect: the warehouse ships without looking at
the order again.
"""

import os


class Order:
    def __init__(self, stage):
        self.stage = stage


class Shipment:
    def __init__(self, parcels):
        self.parcels = parcels


class ShipRequest:
    def __init__(self, parcels):
        self.parcels = parcels


class Refused(Exception):
    pass


def pay(order, request):
    if order.stage != "Placed":
        raise Refused(order.stage)
    order.stage = "Paid"
    request.parcels = 1


def cancel(order, shipment):
    if shipment.parcels:
        raise Refused("already sent")
    order.stage = "Cancelled"


def ship(order, shipment, request):
    if order.stage != "Paid" and os.environ.get("ORDERS_DEMO_BUGGY") != "1":
        raise Refused(order.stage)
    shipment.parcels += request.parcels

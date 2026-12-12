"""Thermal profile GET uses the native experiment addresses and the real gateway."""
from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase


class Thp(FswTestCase):
    exp_responder = ExpModel()

    def test_native_heater_get_set_and_status(self):
        record = bytearray(self.link.txrx(2, 3).expect_ack(2, 3, 32))
        record[0] = 1
        self.assertEqual(self.link.txrx(2, 3, record).expect_ack(2, 3, 32), record)
        self.link.txrx(2, 4).expect_ack(2, 4, 1)
        self.link.txrx(2, 4, bytes([0x10])).expect_ack(2, 4, 1)
        self.link.txrx(2, 3, bytes(32)).expect_err(1)

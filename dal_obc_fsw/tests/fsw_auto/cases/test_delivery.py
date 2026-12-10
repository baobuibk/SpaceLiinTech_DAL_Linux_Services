"""Delivery object configuration, control and status over the flight link."""
import struct

from fsw_auto.fixtures import FswTestCase, Fsw

STAT, CFG, CTL = 0x00, 0x01, 0x02

class DeliveryObject(FswTestCase):
    status = ("steps B1=DONE B2=RUNNING B3=WAITING next=2\n"
              "dose id=42 state=RUNNING busy=1 error=NONE elapsed_ms=150 volume_uL=2.500 flow_uL_min=120.000 valid=1 configured=1 step=2 measuring=1\n"
              "v1=1 v2=2 pump=0 air=1 flow=1 Hz=0 Vpp=0 prime=100 drop=23 delivery_ms=1000 timeout_ms=3000 delay_ms=10 p4=3\n"
              "flow_medium=NO_AIR_DETECTED flow_flags=0x0020 detection_valid=1")
    args = "1 2 0 1 1 0 0 100 23 1000 3000 10 3"

    @classmethod
    def respond(cls, cmd):
        return {"dose_status": cls.status, "dose_config "+cls.args:"OK dose OK",
                "dose_start 2":"QUEUED dose id=42; query dose_status",
                "dose_stop":"OK dose stop requested; query dose_status"}.get(cmd, "ERROR unknown")

    @classmethod
    def setUpClass(cls):
        cls.fsw = Fsw(cls.respond, extra_env={"DAL_EXP_CSP_ENABLE":"0"}).start()
        cls.link = cls.fsw.link

    def test_delivery_config_status_control(self):
        record=struct.pack("<8BHB5IB",1,1,1,1,2,0,1,1,0,0,100,23,1000,3000,10,4)
        self.assertEqual(self.link.txrx(2,CFG,record).expect_ack(2,CFG,32),record)
        actual=self.link.txrx(2,CFG,bytes([1,1,2])+bytes(29)).expect_ack(2,CFG,32)
        self.assertEqual(actual[3:],record[3:])
        status=self.link.txrx(2,CFG,bytes([1,1,3])+bytes(29)).expect_ack(2,CFG,32)
        self.assertEqual(status[:12],bytes([1,1,3,6,0,31,2,2,2,2,1,0]))
        self.assertEqual(struct.unpack_from("<IIffH",status,13),(42,150,2.5,120.0,32))
        self.assertEqual(self.link.txrx(2,STAT).expect_ack(2,STAT,1),bytes([0x40]))
        self.link.txrx(2, CFG, bytes([2, 1, 12]) + bytes(29)).expect_err(1)
        self.assertNotIn("pc_wire_stat", self.fsw.exp.commands)
        self.link.txrx(2,CTL,bytes([1,1,1,2])+bytes(4)).expect_ack(2,CTL,4)
        self.link.txrx(2,CTL,bytes([1,1,2])+bytes(5)).expect_ack(2,CTL,4)
        for name in ("delivery", "dosing"):
            self.assertIn("Delivery v1=1", self.fsw.console.run("exp_cfg",name,"set",*self.args.split()))
            self.assertEqual(self.fsw.exp.commands[-1],"dose_config "+self.args)
            self.assertIn("Delivery id=42", self.fsw.console.run("exp_cfg",name,"status"))
            self.fsw.console.run("exp_ctl",name,"start","2")
            self.assertEqual(self.fsw.exp.commands[-1],"dose_start 2")
        before=len(self.fsw.exp.commands)
        for invalid_p4 in (1, 2, 6):
            self.link.txrx(2,CFG,record[:31] + bytes([invalid_p4])).expect_err(1)
        for reserved in (2,3,4):
            for addr,n in ((CFG,32),(CTL,8)):
                self.link.txrx(2,addr,bytes([reserved,1])+bytes(n-2)).expect_err(1)
        for obj in (1,2):
            for instance in (0,2):
                for addr,n in ((CFG,32),(CTL,8)):
                    self.link.txrx(2,addr,bytes([obj,instance,1])+bytes(n-3)).expect_err(1)
        self.link.txrx(2,CTL,bytes([1,1,1,4])+bytes(4)).expect_err(1)
        self.assertEqual(len(self.fsw.exp.commands),before)

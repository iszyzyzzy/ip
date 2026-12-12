"""用本机 gRPC 服务测试真实硬件驱动的眼屏掉线恢复，无需串口。"""
import json
import os
import socket
import subprocess
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import grpc
from robotd.pb import eyes_pb2 as eye, eyes_pb2_grpc, robot_pb2 as pb, robot_pb2_grpc


class Renderer(eyes_pb2_grpc.EyeControlServicer):
    def __init__(self):
        self.config = None

    def Configure(self, request, context):
        self.config = request
        return eye.Ack()

    def GetState(self, request, context):
        return eye.State()

    def SetExpression(self, request, context):
        self.expression = request.expression
        return eye.Ack()


class ReconnectTest(unittest.TestCase):
    def test_missing_at_start_and_restarted_while_running(self):
        root = Path(__file__).resolve().parents[2]
        cfg = json.loads((root / "robotd/default-config.json").read_text(encoding="utf8"))
        for name in ("neck", "chassis", "left_arm", "right_arm"):
            cfg[name]["enabled"] = True
        for name in ("h7", "left_arm", "right_arm"):
            cfg[name]["port"] = f"missing-robotd-test-{name}"
        cfg["audio"]["enabled"] = False
        with socket.socket() as eye_port, socket.socket() as rpc_port:
            eye_port.bind(("127.0.0.1", 0))
            rpc_port.bind(("127.0.0.1", 0))
            target = f"127.0.0.1:{eye_port.getsockname()[1]}"
            address = f"127.0.0.1:{rpc_port.getsockname()[1]}"
        cfg["eyes"].update(enabled=True, target=target, settings={"mode": "IDLE", "scale": 1.15})
        with tempfile.TemporaryDirectory() as path, ThreadPoolExecutor(2) as pool:
            init = Path(path) / "config.json"
            init.write_text(json.dumps(cfg), encoding="utf8")
            binary = root / "robotd-rs/target/debug" / ("robotd.exe" if os.name == "nt" else "robotd")
            proc = subprocess.Popen([binary, "--listen", address, "--init", init,
                                     "--db", str(Path(path) / "test.db")],
                                    env={**os.environ, "ROBOTD_API_TOKEN": ""})
            with grpc.insecure_channel(address) as channel:
                def wait_eye(online):
                    deadline = time.monotonic() + 8
                    while time.monotonic() < deadline:
                        state = stub.GetState(pb.Empty(), timeout=1)
                        self.assertFalse(state.fault or state.latched, state.fault)
                        eyes = state.devices.fields.get("eyes")
                        if eyes is not None:
                            err = eyes.struct_value.fields.get("error")
                            if (online and err is None) or (
                                not online and err and target in err.string_value
                                and "正在连接" not in err.string_value
                            ):
                                return
                        time.sleep(.05)
                    self.fail(f"眼屏未进入预期状态 online={online}: {state}")

                server = None
                try:
                    grpc.channel_ready_future(channel).result(timeout=6)
                    stub = robot_pb2_grpc.RobotControlStub(channel)
                    wait_eye(False)
                    lease = stub.AcquireControl(pb.AcquireRequest(owner="测试", ttl_ms=15000), timeout=1)
                    state = stub.GetState(pb.Empty(), timeout=1)
                    for name in ("h7", "chassis", "neck", "left_arm", "right_arm"):
                        self.assertTrue(state.devices[name]["error"], name)
                    with self.assertRaises(grpc.RpcError) as error:
                        stub.SetTargets(pb.TargetRequest(token=lease.token, targets=pb.Targets(
                            servo=pb.ServoTarget(position_pwm=1500))), timeout=1)
                    self.assertEqual(error.exception.code(), grpc.StatusCode.UNAVAILABLE)
                    for _ in range(2):
                        renderer = Renderer()
                        server = grpc.server(pool)
                        eyes_pb2_grpc.add_EyeControlServicer_to_server(renderer, server)
                        server.add_insecure_port(target)
                        server.start()
                        wait_eye(True)
                        self.assertAlmostEqual(renderer.config.scale, 1.15)
                        stub.SetTargets(pb.TargetRequest(token=lease.token, targets=pb.Targets(
                            eye_expression=eye.HAPPY)), timeout=1)
                        self.assertEqual(renderer.expression, eye.HAPPY)
                        server.stop(0).wait()
                        wait_eye(False)
                    stub.ReleaseControl(pb.LeaseRequest(token=lease.token), timeout=1)
                finally:
                    if server:
                        server.stop(0).wait()
                    proc.terminate()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    unittest.main()

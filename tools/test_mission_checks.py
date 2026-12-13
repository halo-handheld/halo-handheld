"""Run with python3 -B -m unittest tools.test_mission_checks from the project root."""
import unittest

from tools.harness import audit_bridge_unload
from tools.launch_trace import inspect_trace


def draw(n):
    return (f"1 GU frame={n} bsp=0\n2 SUBMITTED frame={n} list_bytes=100\n"
            f"3 SYNC_RETURN frame={n} state=0\n4 SWAPPED frame={n}\n")


class LaunchTraceTests(unittest.TestCase):
    def test_menu_and_truncated_records_do_not_prove_launch(self):
        menu = "0 DIFFICULTY mid=0\n" + draw(30)
        load = "5 CONFIRM mid=0 difficulty=2\n6 LOADING_VISIBLE mid=0\n7 LOAD_START mid=0\n8 LOAD_DONE\n"
        status = inspect_trace(menu + load + draw(61)[:-1])
        self.assertTrue(status["partial_record"])
        self.assertTrue(status["loading_visible"])
        self.assertEqual(status["difficulty"], "2")
        self.assertEqual(status["presented"], [])

    def test_nonmatching_frames_or_failed_sync_do_not_count(self):
        log = "1 LOAD_DONE\n" + draw(5).replace("SWAPPED frame=5", "SWAPPED frame=6")
        log += draw(7).replace("state=0", "state=1") + draw(8)
        self.assertEqual(inspect_trace(log)["presented"], ["8"])

    def test_read_failure_wins_over_menu_redraw(self):
        log = "1 LOAD_DONE\n" + draw(61)
        log += "6 BSP_REQUEST mid=0 bsp=7\n7 BSP_FAILED mid=0 bsp=7\n" + draw(62)
        status = inspect_trace(log)
        self.assertEqual(status["stage"], "BSP_FAILED")
        self.assertEqual(status["presented"], ["61"])
        self.assertEqual(status["pending_bsp"], "7")

    def test_latest_attempt_isolated(self):
        log = "1 LOAD_FAILED mid=0 reason=INVALID\n2 CONFIRM mid=1 difficulty=3\n3 LOAD_START mid=1\n"
        status = inspect_trace(log + "4 LOAD_DONE\n" + draw(19))
        self.assertFalse(status.get("failed"))
        self.assertEqual(status["mission"], "1")
        self.assertEqual(status["presented"], ["19"])


class BridgeTests(unittest.TestCase):
    def test_transport_checks_reject_early_stop_and_out_of_order_release(self):
        rows = []
        for i in range(80):
            seated = max(0, 7 - i // 6)
            rows.append(dict(frame=i, active_bipeds=8, ai_riders=seated, ai_paused=seated,
                             ai_grounded=7 - seated, ai_avg_speed=1.0, ai_combat_cnt=2, active_proj=1))
        self.assertTrue(all(audit_bridge_unload(rows)[0].values()))
        self.assertFalse(all(audit_bridge_unload(rows[:40])[0].values()))
        rows[12]["ai_riders"] += 1
        self.assertFalse(audit_bridge_unload(rows)[0]["six_tick_spacing"])
        self.assertFalse(all(audit_bridge_unload([{}])[0].values()))


if __name__ == "__main__":
    unittest.main()

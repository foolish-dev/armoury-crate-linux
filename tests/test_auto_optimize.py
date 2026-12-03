import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from modules.power_controller import POWER_PROFILES, PowerController, recommend_profile  # noqa: E402


def test_battery_charge_decides_the_profile():
    assert recommend_profile(False, 10, 90)[0] == "emergency"
    assert recommend_profile(False, 15, 0)[0] == "emergency"
    assert recommend_profile(False, 16, 0)[0] == "battery"
    assert recommend_profile(False, 40, 0)[0] == "battery"
    assert recommend_profile(False, 41, 95)[0] == "efficient"
    assert recommend_profile(False, None, 0)[0] == "efficient"


def test_mains_load_decides_the_profile():
    assert recommend_profile(True, 100, 5)[0] == "balanced"
    assert recommend_profile(True, 100, 59)[0] == "balanced"
    assert recommend_profile(True, 100, 60)[0] == "performance"
    assert recommend_profile(True, 20, None)[0] == "balanced"
    # An unknown power source is treated as mains.
    assert recommend_profile(None, None, 80)[0] == "performance"


def test_every_recommendation_is_a_real_profile():
    for plugged in (True, False, None):
        for percent in (None, 5, 30, 90):
            for cpu in (None, 0, 100):
                assert recommend_profile(plugged, percent, cpu)[0] in POWER_PROFILES


class _Notifier:
    def __init__(self):
        self.sent = []

    def notify(self, *args, **kwargs):
        self.sent.append(args)


def _controller(plugged, percent, current):
    controller = PowerController.__new__(PowerController)
    controller.notifier = _Notifier()
    controller.available = True
    controller.current_profile = current
    controller.applied = []
    controller.get_battery_info = lambda: {"plugged": plugged, "percent": percent}

    def set_profile(profile):
        controller.applied.append(profile)
        controller.current_profile = profile
        return True

    controller.set_profile = set_profile
    return controller


def test_auto_optimize_applies_the_recommendation():
    controller = _controller(False, 30, "performance")
    assert controller.auto_optimize(10) == "battery"
    assert controller.applied == ["battery"]


def test_auto_optimize_leaves_a_matching_profile_alone():
    controller = _controller(True, 100, "balanced")
    assert controller.auto_optimize(5) == "balanced"
    assert controller.applied == []
    assert controller.notifier.sent and "Already on balanced" in controller.notifier.sent[0][1]


def test_auto_optimize_does_nothing_without_the_backend():
    controller = _controller(True, 100, "balanced")
    controller.available = False
    assert not controller.auto_optimize(90)
    assert controller.applied == []

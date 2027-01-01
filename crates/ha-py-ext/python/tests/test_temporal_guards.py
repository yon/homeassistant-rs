"""Exercise temporal guards through the public native extension."""

import pytest
from ha_core_rs import HomeAssistant


@pytest.fixture
def evaluator():
    """Provide a synthetic sun entity so admission cannot hide behind lookup."""
    hass = HomeAssistant()
    hass.states.set("sun.sun", "above_horizon", {"next_rising": "2000-01-01T06:00:00Z"})
    return hass.condition_evaluator


def test_omitted_and_selected_weekdays_remain_executable(evaluator):
    """Leave time unfiltered when absent, and retain a selected list."""
    assert evaluator.evaluate({"condition": "time", "after": "00:00"}) is True
    assert (
        evaluator.evaluate(
            {
                "condition": "time",
                "weekday": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"],
            }
        )
        is True
    )


@pytest.mark.parametrize("weekday", [[], None], ids=["empty", "null"])
def test_empty_weekdays_cannot_match_through_the_extension(evaluator, weekday):
    """An explicit empty selection must never pass, even with a clock bound."""
    guard = {"condition": "time", "after": "00:00", "weekday": weekday}
    assert evaluator.evaluate(guard) is False


@pytest.mark.parametrize("fields", [{}, {"after_offset": "-00:10:00"}])
def test_sun_without_a_bound_is_invalid_through_the_extension(evaluator, fields):
    """Reject missing bounds before requesting the sun state or evaluating."""
    with pytest.raises(ValueError, match="before.*after"):
        evaluator.evaluate({"condition": "sun", **fields})


def test_sun_with_a_bound_remains_executable(evaluator):
    """A real bound still admits and evaluates the guard."""
    assert evaluator.evaluate({"condition": "sun", "after": "sunrise"}) is True

"""Exercise admission on the public Rust condition evaluator in the extension."""

import pytest
from ha_core_rs import HomeAssistant


@pytest.fixture
def evaluator():
    """Provide two synthetic numeric states in the native store."""
    hass = HomeAssistant()
    hass.states.set("sensor.reading", "20")
    hass.states.set("sensor.limit", "21")
    return hass.condition_evaluator


def numeric(**bounds):
    """Return a numeric condition on the fixture's reading."""
    return {"condition": "numeric_state", "entity_id": "sensor.reading", **bounds}


def test_numeric_condition_without_any_bound_is_invalid(evaluator):
    """A usable reading cannot make an empty comparison true."""
    with pytest.raises(ValueError, match="at least one of"):
        evaluator.evaluate(numeric())


@pytest.mark.parametrize(
    ("method", "first_bound"), [("evaluate_all", 20), ("evaluate_any", 15)]
)
def test_numeric_batch_validates_every_member_before_short_circuiting(
    evaluator, method, first_bound
):
    """A short circuit cannot hide a malformed later condition."""
    with pytest.raises(ValueError, match="at least one of"):
        getattr(evaluator, method)([numeric(above=first_bound), numeric()])


def test_numeric_string_is_a_literal_bound(evaluator):
    """A stock numeric string is not the name of another entity."""
    assert evaluator.evaluate(numeric(above="15")) is True
    assert evaluator.evaluate(numeric(above="20")) is False


def test_legitimate_conditions_keep_their_evaluation_results(evaluator):
    """Preserve reference resolution, comparison, and list truth rules."""
    assert evaluator.evaluate(numeric(above=15, below="sensor.limit")) is True
    assert evaluator.evaluate(numeric(below=20)) is False
    assert evaluator.evaluate_all([numeric(above=15), numeric(below=20)]) is False
    assert evaluator.evaluate_any([numeric(below=20), numeric(above=15)]) is True
    assert evaluator.evaluate_all([]) is True
    assert evaluator.evaluate_any([]) is False


def test_existing_numeric_template_can_read_supplied_variables(evaluator):
    """Admission preserves an evaluable template and its caller's variables."""
    condition = numeric(above=15, value_template="{{ reading }}")
    assert evaluator.evaluate(condition, {"reading": 20}) is True
    assert evaluator.evaluate(condition, {"reading": 15}) is False

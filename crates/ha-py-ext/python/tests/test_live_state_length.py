"""Check length at the compiled Rust state machine's public binding."""

import pytest
from ha_core_rs import HomeAssistant


@pytest.mark.parametrize(
    ("writer", "force"), [("set", False), ("async_set", False), ("async_set", True)]
)
def test_public_write_preserves_255_multibyte_characters(writer: str, force: bool):
    """A state at the character limit survives a public write unchanged."""
    states = HomeAssistant().states
    value = "é" * 255

    getattr(states, writer)(
        "light.bowl", value, **({"force_update": True} if force else {})
    )

    assert states.get_state("light.bowl") == value


@pytest.mark.parametrize(
    ("writer", "force"), [("set", False), ("async_set", False), ("async_set", True)]
)
def test_public_write_rejects_256_ascii_characters_without_changing_state(
    writer: str, force: bool
):
    """A rejected public write leaves the previous value untouched."""
    states = HomeAssistant().states
    states.async_set("light.bowl", "off")
    previous = states.get("light.bowl")

    with pytest.raises(ValueError, match=r"Invalid state with length 256\b"):
        getattr(states, writer)(
            "light.bowl", "o" * 256, **({"force_update": True} if force else {})
        )

    current = states.get("light.bowl")
    assert (current.state, current.last_changed, current.last_updated) == (
        previous.state,
        previous.last_changed,
        previous.last_updated,
    )

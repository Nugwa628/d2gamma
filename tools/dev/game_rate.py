"""The game's tick rate, read from its source, for the tools that count ticks.

    import game_rate; game_rate.GAME_HZ
"""
from pathlib import Path
import re

SOURCE = Path(__file__).resolve().parents[2] / "crates/d2-sim/src/tick/rate.rs"


def read(path=SOURCE):
    """Ticks per second of `TickRate::GAME`."""
    found = re.findall(r"pub const GAME: TickRate = TickRate \{ hz: (\d+) \};", Path(path).read_text(encoding="utf-8"))
    if len(found) != 1:
        raise RuntimeError(f"{path}: expected one `pub const GAME: TickRate = TickRate {{ hz: N }};`")
    return int(found[0])


GAME_HZ = read()

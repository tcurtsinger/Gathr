"""A made-up timer."""

DEFAULT_MS = 6


# A timer.
@dataclass
class Timer:
    due: int = DEFAULT_MS

    @log
    def fire(self) -> None:
        """Run it."""
        self.due = 0

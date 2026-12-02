package gathr.timing;

/**
 * A timer that fires once.
 */
@SuppressWarnings("unused")
public class Timer {
    private int a, b;

    /** How a timer stands. */
    public enum State {
        IDLE,
        FIRED;
    }

    /** Fire it now. */
    @Override
    public void fire() {
        a = b;
    }
}

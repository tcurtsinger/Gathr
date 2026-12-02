#include <vector>

namespace gathr::timing {

enum class State { Idle, Fired };

/// A timer that calls back once.
class Timer {
public:
    void fire();

private:
    State state_ = State::Idle;
};

/// Fire once.
void Timer::fire() {
    state_ = State::Fired;
}

} // namespace gathr::timing

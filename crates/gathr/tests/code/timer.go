// Package timing is made up.
package timing

const (
	// Idle is a timer not armed.
	Idle State = iota
	Fired
)

// State is how a timer stands.
type State int

// Timer fires once.
type Timer struct {
	// Due is when it fires.
	Due   int
	state State
}

// Fire runs it.
func (t *Timer) Fire() {
	t.state = Fired
}

// New makes a timer.
func New() *Timer { return &Timer{} }

#include <stdint.h>

/**
 * One timer.
 */
typedef struct timer {
    uint64_t due; /* when it fires */
    struct timer *next;
} timer_t;

enum timer_state {
    TIMER_IDLE,
    TIMER_FIRED = 4,
};

static int a, b;

/* Fire a timer. */
int timer_fire(timer_t *t);

int timer_fire(timer_t *t)
{
    t->due = 0;
    return a + b;
}

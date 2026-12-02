using System;

namespace Gathr.Timing
{
    public enum TimerState
    {
        Idle,
        Fired,
    }

    /// <summary>A timer that fires once.</summary>
    [Serializable]
    public class Timer
    {
        private int _a, _b;

        /// <summary>Fire it now.</summary>
        [Obsolete("Use FireAsync")]
        public void Fire()
        {
            _a = _b;
        }
    }
}

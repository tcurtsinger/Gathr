// A made-up timer in plain JavaScript.
const DEFAULT_MS = 5;

/** Prototype style. */
function Old() {}
Old.prototype.fire = function () {
  return DEFAULT_MS;
};

exports.extra = () => 2;
module.exports = { Old };

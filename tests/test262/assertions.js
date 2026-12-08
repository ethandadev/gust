// Small Test262 harness override for Gust's first script profile.
function gustTest262ReportFailure(message) {
    print("Gust Test262 assertion failure");
    if (message !== undefined) print(message);
}

function gustTest262SameValue(left, right) {
    if (left === right) return left !== 0 || 1 / left === 1 / right;
    return left !== left && right !== right;
}

function assert(condition, message) {
    if (condition !== true) gustTest262ReportFailure(message);
}

assert.sameValue = function (actual, expected, message) {
    if (!gustTest262SameValue(actual, expected)) gustTest262ReportFailure(message);
};

assert.notSameValue = function (actual, unexpected, message) {
    if (gustTest262SameValue(actual, unexpected)) gustTest262ReportFailure(message);
};

function $DONOTEVALUATE() {
    gustTest262ReportFailure("Expected parsing to fail before evaluation");
}

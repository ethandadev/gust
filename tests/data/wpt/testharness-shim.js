// A small, synchronous stand-in for the Web Platform Tests testharness.js.
//
// The real testharness.js needs Promise, timers, JSON, Object.keys, classes,
// Proxy and a large part of the DOM, which Gust's JavaScript engine does not
// have yet, so it cannot run there. This shim implements the commonly used
// subset of the testharness API and is deliberately written in plain ES5,
// restricted to what Gust's engine supports today: no String(), Number(),
// JSON, Array.prototype.join/indexOf/slice, String.prototype.replace/charAt,
// Function.prototype.apply, or Object.prototype.*.call. Internal helpers use
// a __h_ prefix because page scripts share one global scope with the tests.
//
// Semantics that differ from upstream, on purpose and visibly:
//   * Tests run synchronously. async_test() and promise_test() are reported
//     as NOTRUN unless an async_test completes before the script ends.
//   * Results are returned by throwing one Error whose message starts with
//     GUSTWPT1; Gust prints uncaught page errors on stderr and the runner
//     parses that line. Nothing is written to the page.
//
// Status codes in the report: P pass, F fail, N not run (async, unsupported
// harness feature, or an unmet assert_implements precondition), E harness
// error (setup() threw).

var __h_tests = [];
var __h_harnessErrors = [];

function __h_join(list, separator) {
  var out = "";
  for (var i = 0; i < list.length; i++) {
    if (i > 0) { out = out + separator; }
    out = out + list[i];
  }
  return out;
}

function __h_replaceAll(text, from, to) {
  return __h_join(text.split(from), to);
}

function __h_clean(text, limit) {
  var s = "" + text;
  s = __h_replaceAll(s, "\r", " ");
  s = __h_replaceAll(s, "\n", " ");
  s = __h_replaceAll(s, "~#~", "~ #~");
  s = __h_replaceAll(s, "~|~", "~ |~");
  if (s.length > limit) { s = s.slice(0, limit) + "..."; }
  return s;
}

function format_value(v) {
  var t = typeof v;
  if (t === "string") { return "\"" + __h_clean(v, 60) + "\""; }
  if (v === null) { return "null"; }
  if (t === "undefined") { return "undefined"; }
  if (t === "number") {
    if (v === 0 && 1 / v < 0) { return "-0"; }
    return "" + v;
  }
  if (t === "boolean") { return "" + v; }
  if (t === "function") { return "function"; }
  if (Array.isArray(v)) {
    var parts = [];
    for (var i = 0; i < v.length && i < 6; i++) { parts.push(format_value(v[i])); }
    return "[" + __h_join(parts, ", ") + (v.length > 6 ? ", ..." : "") + "]";
  }
  return "object";
}

function __h_AssertionError(message) {
  this.name = "AssertionError";
  this.message = message;
}

function __h_Skip(message) {
  this.name = "Skip";
  this.message = message;
}

function __h_fail(assertion, description, message) {
  var text = assertion + ": " + message;
  if (description) { text = text + " (" + __h_clean(description, 80) + ")"; }
  throw new __h_AssertionError(text);
}

function __h_same(x, y) {
  if (x === y) { return x !== 0 || 1 / x === 1 / y; }
  return x !== x && y !== y;
}

function __h_describe(e) {
  if (e === null || e === undefined) { return "threw " + format_value(e); }
  if (typeof e === "object" || typeof e === "function") {
    var name = e.name === undefined ? "Error" : e.name;
    var message = e.message === undefined ? "" : e.message;
    return __h_clean(name + ": " + message, 200);
  }
  return "threw " + format_value(e);
}

function __h_Test(name) {
  this.name = name === undefined ? "(unnamed)" : name;
  this.status = "N";
  this.message = "did not complete (asynchronous test)";
  this.finished = false;
  this.cleanups = [];
  __h_tests.push(this);
}

__h_Test.prototype.finish = function (error) {
  if (this.finished) { return; }
  if (error === undefined) {
    this.status = "P";
    this.message = "";
  } else if (error instanceof __h_Skip) {
    this.status = "N";
    this.message = error.message;
  } else {
    this.status = "F";
    this.message = __h_describe(error);
  }
  this.runCleanups();
  this.finished = true;
};

__h_Test.prototype.runCleanups = function () {
  while (this.cleanups.length) {
    var f = this.cleanups.pop();
    try { f(); } catch (e) { }
  }
};

__h_Test.prototype.step = function (func, thisObj, a, b, c, d) {
  return func.call(thisObj === undefined ? this : thisObj, a, b, c, d);
};

__h_Test.prototype.add_cleanup = function (f) { this.cleanups.push(f); };

__h_Test.prototype.done = function () { this.finish(undefined); };

__h_Test.prototype.step_func = function (f, thisObj) {
  var t = this;
  return function (a, b, c, d) {
    try { return f.call(thisObj === undefined ? this : thisObj, a, b, c, d); }
    catch (e) { t.finish(e); }
  };
};

__h_Test.prototype.step_func_done = function (f, thisObj) {
  var t = this;
  return function (a, b, c, d) {
    try {
      if (f) { f.call(thisObj === undefined ? this : thisObj, a, b, c, d); }
      t.done();
    } catch (e) { t.finish(e); }
  };
};

__h_Test.prototype.unreached_func = function (description) {
  var t = this;
  return function () {
    t.finish(new __h_AssertionError("unreached: " + (description || "unreachable callback ran")));
  };
};

__h_Test.prototype.step_timeout = function () { return 0; };

function test(func, name, properties) {
  var t = new __h_Test(name);
  var error;
  try { func.call(t, t); } catch (e) {
    error = e === undefined ? new __h_AssertionError("threw undefined") : e;
  }
  t.finish(error);
  return t;
}

function async_test(a, b, c) {
  var func = typeof a === "function" ? a : undefined;
  var name = typeof a === "function" ? b : a;
  var t = new __h_Test(name);
  if (func) {
    try { func.call(t, t); } catch (e) { t.finish(e); }
  }
  return t;
}

function promise_test(func, name) {
  var t = new __h_Test(name);
  t.message = "promise_test is not supported by the synchronous shim";
  return t;
}

function setup(func, properties) {
  if (typeof func === "function") {
    try { func(); } catch (e) { __h_harnessErrors.push("setup: " + __h_describe(e)); }
  }
}

var promise_setup = setup;

function generate_tests(func, args, properties) {
  for (var i = 0; i < args.length; i++) {
    (function (entry) {
      test(function () { func(entry[1], entry[2], entry[3], entry[4], entry[5]); }, entry[0]);
    })(args[i]);
  }
}

function done() { }
function add_completion_callback() { }
function add_result_callback() { }
function add_start_callback() { }
function step_timeout() { return 0; }

var GLOBAL = {
  isWindow: function () { return true; },
  isWorker: function () { return false; },
  isShadowRealm: function () { return false; }
};

// ---- assertions ----------------------------------------------------------

function assert_true(actual, description) {
  if (actual !== true) { __h_fail("assert_true", description, "expected true got " + format_value(actual)); }
}
function assert_false(actual, description) {
  if (actual !== false) { __h_fail("assert_false", description, "expected false got " + format_value(actual)); }
}
function assert_equals(actual, expected, description) {
  if (!__h_same(actual, expected)) {
    __h_fail("assert_equals", description, "expected " + format_value(expected) + " but got " + format_value(actual));
  }
}
function assert_not_equals(actual, expected, description) {
  if (__h_same(actual, expected)) {
    __h_fail("assert_not_equals", description, "got disallowed value " + format_value(actual));
  }
}
function assert_array_equals(actual, expected, description) {
  if (actual === null || actual === undefined || typeof actual.length !== "number") {
    __h_fail("assert_array_equals", description, "value is " + format_value(actual) + ", expected array-like");
  }
  if (actual.length !== expected.length) {
    __h_fail("assert_array_equals", description, "lengths differ, expected " + expected.length + " got " + actual.length);
  }
  for (var i = 0; i < expected.length; i++) {
    if (!__h_same(actual[i], expected[i])) {
      __h_fail("assert_array_equals", description,
        "property " + i + ", expected " + format_value(expected[i]) + " but got " + format_value(actual[i]));
    }
  }
}
function assert_approx_equals(actual, expected, epsilon, description) {
  var diff = actual - expected;
  if (diff < 0) { diff = -diff; }
  if (!(diff <= epsilon)) {
    __h_fail("assert_approx_equals", description, "expected " + expected + " +/- " + epsilon + " but got " + actual);
  }
}
function assert_less_than(actual, expected, description) {
  if (!(actual < expected)) { __h_fail("assert_less_than", description, "expected a number less than " + expected + " but got " + format_value(actual)); }
}
function assert_greater_than(actual, expected, description) {
  if (!(actual > expected)) { __h_fail("assert_greater_than", description, "expected a number greater than " + expected + " but got " + format_value(actual)); }
}
function assert_less_than_equal(actual, expected, description) {
  if (!(actual <= expected)) { __h_fail("assert_less_than_equal", description, "expected <= " + expected + " but got " + format_value(actual)); }
}
function assert_greater_than_equal(actual, expected, description) {
  if (!(actual >= expected)) { __h_fail("assert_greater_than_equal", description, "expected >= " + expected + " but got " + format_value(actual)); }
}
function assert_in_array(actual, expected, description) {
  for (var i = 0; i < expected.length; i++) { if (__h_same(actual, expected[i])) { return; } }
  __h_fail("assert_in_array", description, "value " + format_value(actual) + " not in array");
}
function assert_regexp_match(actual, expected, description) {
  if (!expected.test(actual)) {
    __h_fail("assert_regexp_match", description, "expected " + format_value(actual) + " to match the pattern");
  }
}
function assert_class_string(object, classString, description) {
  var actual = Object.prototype.toString.call(object);
  if (actual !== "[object " + classString + "]") {
    __h_fail("assert_class_string", description, "expected [object " + classString + "] but got " + actual);
  }
}
function assert_own_property(object, name, description) {
  if (object === null || object === undefined || !object.hasOwnProperty(name)) {
    __h_fail("assert_own_property", description, "expected property " + format_value(name) + " missing");
  }
}
function assert_not_own_property(object, name, description) {
  if (object !== null && object !== undefined && object.hasOwnProperty(name)) {
    __h_fail("assert_not_own_property", description, "unexpected property " + format_value(name) + " is present");
  }
}
function assert_idl_attribute(object, name, description) {
  if (!(name in object)) { __h_fail("assert_idl_attribute", description, "property " + format_value(name) + " not found"); }
}
function assert_unreached(description) {
  __h_fail("assert_unreached", description, "reached unreachable code");
}
function assert_implements(condition, description) {
  if (!condition) { throw new __h_Skip("assert_implements: " + __h_clean(description || "feature not implemented", 100)); }
}
function assert_implements_optional(condition, description) {
  if (!condition) { throw new __h_Skip("assert_implements_optional: " + __h_clean(description || "optional feature", 100)); }
}

function __h_matchesJs(e, constructor) {
  if (e === null || e === undefined) { return false; }
  if (typeof constructor === "function" && e instanceof constructor) { return true; }
  return typeof constructor === "function" && e.name !== undefined && e.name === constructor.name;
}
function assert_throws_js(constructor, func, description) {
  var threw = false, caught;
  try { func.call(this); } catch (e) { threw = true; caught = e; }
  if (!threw) { __h_fail("assert_throws_js", description, "function did not throw"); }
  if (!__h_matchesJs(caught, constructor)) {
    __h_fail("assert_throws_js", description, "expected " + (constructor && constructor.name) + " but got " + __h_describe(caught));
  }
}
function assert_throws_dom(type, a, b, c) {
  var func = typeof a === "function" ? a : b;
  var description = typeof a === "function" ? b : c;
  var threw = false, caught;
  try { func.call(this); } catch (e) { threw = true; caught = e; }
  if (!threw) { __h_fail("assert_throws_dom", description, "function did not throw"); }
  if (caught === null || caught === undefined || (caught.name !== type && caught.code !== type)) {
    __h_fail("assert_throws_dom", description, "expected " + format_value(type) + " but got " + __h_describe(caught));
  }
}
function assert_throws_exactly(exception, func, description) {
  var threw = false, caught;
  try { func.call(this); } catch (e) { threw = true; caught = e; }
  if (!threw) { __h_fail("assert_throws_exactly", description, "function did not throw"); }
  if (caught !== exception) { __h_fail("assert_throws_exactly", description, "threw a different value than expected"); }
}
function assert_throws(code, func, description) {
  assert_throws_dom(code, func, description);
}

// ---- reporting -----------------------------------------------------------

function __gust_wpt_report() {
  var records = ["GUSTWPT1"];
  for (var i = 0; i < __h_harnessErrors.length; i++) {
    records.push("E~|~harness~|~" + __h_clean(__h_harnessErrors[i], 160));
  }
  for (var j = 0; j < __h_tests.length; j++) {
    var t = __h_tests[j];
    t.runCleanups();
    records.push(t.status + "~|~" + __h_clean(t.name, 100) + "~|~" + __h_clean(t.message, 160));
  }
  throw new Error(__h_join(records, "~#~"));
}

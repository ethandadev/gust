// Compile-time switch for the test-only trust hooks.
//
// GUST_TEST_HOOKS is 1 in debug and test builds and in builds made with the `test-hooks` cargo
// feature (build_support.rs passes -DGUST_TEST_HOOKS=0/1). It is 0 in an ordinary release build.
//
// When it is 1 a script can add one extra root certificate, for loopback hosts only, so the real
// window can talk to a local HTTPS fixture (GUST_TEST_FIXTURE_ROOT in app.m, the fixtureRoot
// arguments of the loaders, GustDownloadManager.fixtureRootCertificate). When it is 0 all of that
// is compiled out or ignored, and the exported setter functions are no-ops.
#ifndef GUST_TEST_HOOKS_H
#define GUST_TEST_HOOKS_H

#ifndef GUST_TEST_HOOKS
#define GUST_TEST_HOOKS 0
#endif

#endif

static BOOL verifyRendererDynamicImports(id<GustRenderer> remote) {
    const uint64_t documentID = 5;
    dispatch_semaphore_t completed = dispatch_semaphore_create(0);
    NSString *documentURL = @"https://example.test/index.html";
    NSString *referrer = @"https://example.test/scripts/classic.js";
    BOOL (^isCancelled)(void) = ^BOOL{ return NO; };
    NSError *policyError = nil;
    if (GustLoadDynamicModuleGraph(documentURL, referrer, @"https://other.test/entry.js",
                                  isCancelled, &policyError) ||
        policyError.code != GustModuleErrorOriginPolicy) return NO;
    if (GustLoadDynamicModuleGraph(documentURL, referrer, @"entry.js", isCancelled, &policyError) ||
        policyError.code != GustModuleErrorInvalidURL) return NO;

    NSData *html = [@"<!doctype html><title>Waiting</title>"
                    "<script src='/classic.js'></script>" dataUsingEncoding:NSUTF8StringEncoding];
    NSString *script = @"const title = document.querySelector('title');"
                       "import('./entry.js').then(namespace => { title.textContent = namespace.label; });"
                       "import('./missing.js').catch(() => { title.textContent += ' / rejected'; });";
    __block NSNumber *entryRequest;
    __block NSNumber *missingRequest;
    [remote renderHTML:html documentID:documentID documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        resources:@[@[@0, @0, script, referrer]] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)timing;
            NSArray *batch = links.lastObject;
            if (!error && data.length == 200 * 100 * 4 && [title isEqualToString:@"Waiting"] &&
                batch.count == 2 && [batch[0] isEqual:@"module"] && [batch[1] count] == 2) {
                for (NSArray *command in batch[1]) {
                    if (command.count != 3 || ![command[1] isEqual:referrer]) continue;
                    if ([command[2] isEqual:@"./entry.js"]) entryRequest = command[0];
                    if ([command[2] isEqual:@"./missing.js"]) missingRequest = command[0];
                }
            }
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !entryRequest || !missingRequest) return NO;

    NSString *entry = @"https://example.test/scripts/entry.js";
    NSString *dependency = @"https://example.test/scripts/dependency.js";
    NSArray *graph = @[entry, @[
        @[entry, @"import { value } from './dependency.js'; export const label = value;",
          @[@[@"./dependency.js", dependency]]],
        @[dependency, @"export const value = 'Imported';", @[]],
    ]];
    __block BOOL ignoredStaleResult = NO;
    [remote completeModuleImport:documentID - 1 request:entryRequest.unsignedIntValue graph:graph
        error:nil reply:^(BOOL accepted, NSArray *commands) {
            ignoredStaleResult = !accepted && commands.count == 0;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !ignoredStaleResult) return NO;

    __block BOOL loaded = NO;
    [remote completeModuleImport:documentID request:entryRequest.unsignedIntValue graph:graph
        error:nil reply:^(BOOL accepted, NSArray *commands) {
            loaded = accepted && commands.count == 0;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !loaded) return NO;

    __block BOOL rejected = NO;
    [remote completeModuleImport:documentID request:missingRequest.unsignedIntValue graph:nil
        error:@"Invalid module response" reply:^(BOOL accepted, NSArray *commands) {
            rejected = accepted && commands.count == 0;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !rejected) return NO;

    __block BOOL painted = NO;
    [remote renderHTML:html documentID:documentID documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        resources:@[] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)links;
            (void)timing;
            painted = !error && data.length == 200 * 100 * 4 && [title isEqualToString:@"Imported / rejected"];
            dispatch_semaphore_signal(completed);
        }];
    return awaitSignal(completed, 10) && painted;
}

// A script inserted at run time: the renderer asks for its source in a trailing "script" row, runs
// the answer, and refuses a stale document or an unknown token.
static BOOL verifyRendererInsertedScripts(id<GustRenderer> remote) {
    const uint64_t documentID = 6;
    dispatch_semaphore_t completed = dispatch_semaphore_create(0);
    NSData *html = [@"<!doctype html><title>Waiting</title><div id='holder'></div>"
                    "<script src='/loader.js'></script>" dataUsingEncoding:NSUTF8StringEncoding];
    NSString *loader = @"var s = document.createElement('script');"
                       "s.setAttribute('src', '/later.js');"
                       "s.onload = function () { document.querySelector('title').textContent += ' loaded'; };"
                       "document.getElementById('holder').appendChild(s);";
    __block NSNumber *token;
    [remote renderHTML:html documentID:documentID documentURL:@"https://example.test/index.html" csp:@""
        cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        resources:@[@[@0, @0, loader, @"https://example.test/loader.js"]] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)timing;
            NSArray *batch = links.lastObject;
            if (!error && data.length == 200 * 100 * 4 && [title isEqualToString:@"Waiting"] &&
                batch.count == 2 && [batch[0] isEqual:@"script"] && [batch[1] count] == 1) {
                NSArray *fetch = batch[1][0];
                if (fetch.count == 3 && [fetch[1] isEqual:@"https://example.test/later.js"] &&
                    [fetch[2] isEqual:@0]) token = fetch[0];
            }
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !token) return NO;

    __block BOOL ignored = NO;
    [remote completeInsertedScript:documentID - 1 token:token.unsignedIntValue source:@"1" url:@"https://example.test/later.js"
        error:@"" reply:^(BOOL accepted, NSArray *commands) {
            ignored = !accepted && commands.count == 0;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !ignored) return NO;

    __block BOOL ran = NO;
    [remote completeInsertedScript:documentID token:token.unsignedIntValue
        source:@"document.querySelector('title').textContent = 'Ran';"
        url:@"https://example.test/later.js" error:@"" reply:^(BOOL accepted, NSArray *commands) {
            ran = accepted && commands.count == 0;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !ran) return NO;

    __block BOOL replayRefused = NO;
    [remote completeInsertedScript:documentID token:token.unsignedIntValue source:@"1"
        url:@"https://example.test/later.js" error:@"" reply:^(BOOL accepted, NSArray *commands) {
            replayRefused = !accepted && commands.count == 0;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !replayRefused) return NO;

    __block BOOL painted = NO;
    [remote renderHTML:html documentID:documentID documentURL:@"https://example.test/index.html" csp:@""
        cookies:@"" scriptsAllowed:YES stylesAllowed:YES resources:@[] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)links;
            (void)timing;
            painted = !error && data.length == 200 * 100 * 4 && [title isEqualToString:@"Ran loaded"];
            dispatch_semaphore_signal(completed);
        }];
    return awaitSignal(completed, 10) && painted;
}

static BOOL verifyWebPlatform(id<GustRenderer> remote) {
    const uint64_t documentID = 4;
    dispatch_semaphore_t completed = dispatch_semaphore_create(0);
    NSData *html = [@"<!doctype html><title>Before module</title>"
                    "<style>body { margin: 0 } main { display: flex; width: 200px; height: 100px; "
                    "justify-content: end; align-items: center }</style>"
                    "<main><video id='clip' width='120' height='60' muted controls></video></main>"
                    "<script type='module' src='/entry.js'></script>" dataUsingEncoding:NSUTF8StringEncoding];
    __block NSNumber *slot;
    [remote prepareHTML:html documentID:documentID documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        reply:^(NSArray *requests, NSString *error) {
            NSArray *entry = requests.firstObject;
            if (!error && requests.count == 1 && IsResourceEntry(entry) &&
                [entry[1] isEqual:@2] && [entry[2] isEqual:@"/entry.js"]) {
                slot = entry[0];
            }
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !slot) return NO;

    NSString *entryURL = @"https://example.test/entry.js";
    NSString *dependencyURL = @"https://example.test/settings.js";
    NSString *socketURL = @"wss://example.test/chat";
    NSString *entrySource = @"import { endpoint, greeting } from './settings.js';"
                             "const title = document.querySelector('title');"
                             "const socket = new WebSocket(endpoint);"
                             "title.textContent = 'Module loaded';"
                             "socket.addEventListener('open', () => socket.send(greeting));"
                             "socket.onmessage = event => {"
                             "  title.textContent = event.data;"
                             "  document.getElementById('clip').setAttribute('src', '/clip.mp4');"
                             "};"
                             "const clip = document.getElementById('clip');"
                             "clip.addEventListener('timeupdate', event => {"
                             "  globalThis.Promise.resolve(event.isTrusted).then(trusted => {"
                             "    const sample = JSON.parse('{\"duration\":7}');"
                             "    if (trusted && clip.duration === sample.duration && clip.currentTime === 2) {"
                             "      title.textContent = 'Video time verified';"
                             "    }"
                             "  });"
                             "});";
    NSString *dependencySource = @"export const endpoint = 'wss://example.test/chat';"
                                  "export const greeting = 'hello é';";
    NSArray *graph = @[@[entryURL, entrySource, @[@[@"./settings.js", dependencyURL]]],
                       @[dependencyURL, dependencySource, @[]]];
    NSArray *expectedOpen = @[@"socket", @[@[@0, @0, socketURL, @0]]];
    __block BOOL opened = NO;
    [remote renderHTML:html documentID:documentID documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        resources:@[@[slot, @2, @[entryURL, graph]]] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)timing;
            opened = !error && data.length == 200 * 100 * 4 &&
                [title isEqualToString:@"Module loaded"] && [links.lastObject isEqual:expectedOpen];
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !opened) return NO;

    __block BOOL sent = NO;
    [remote socketEvent:documentID socket:0 kind:0 text:@"" code:0 clean:NO reply:^(NSArray *commands) {
        sent = [commands isEqualToArray:@[@[@1, @0, @"hello é", @0]]];
        dispatch_semaphore_signal(completed);
    }];
    if (!awaitSignal(completed, 10) || !sent) return NO;

    NSString *message = @"Echo reçu";
    __block BOOL received = NO;
    [remote socketEvent:documentID socket:0 kind:1 text:message code:0 clean:NO reply:^(NSArray *commands) {
        received = [commands isEqualToArray:@[]];
        dispatch_semaphore_signal(completed);
    }];
    if (!awaitSignal(completed, 10) || !received) return NO;

    __block NSNumber *videoNode;
    [remote renderHTML:html documentID:documentID documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES resources:@[]
        width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)timing;
            if (!error && data.length == 200 * 100 * 4 && [title isEqualToString:message]) {
                for (NSArray *entry in links) {
                    if (entry.count != 5 || ![entry[4] isKindOfClass:NSArray.class]) continue;
                    NSArray *video = entry[4];
                    if (video.count == 4 && [video[0] isKindOfClass:NSNumber.class] &&
                        [[video subarrayWithRange:NSMakeRange(1, 3)] isEqualToArray:@[@"/clip.mp4", @YES, @YES]] &&
                        [[entry subarrayWithRange:NSMakeRange(0, 4)] isEqualToArray:@[@80, @20, @120, @60]]) {
                        videoNode = video[0];
                        break;
                    }
                }
            }
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !videoNode) return NO;
    __block BOOL ignoredOldSource = NO;
    [remote videoEvent:documentID node:videoNode.unsignedLongLongValue source:@"/previous.mp4"
        kind:GustMediaEventTimeUpdate time:99 duration:99 paused:NO ended:NO ready:3 network:2
        reply:^(BOOL changed) {
            ignoredOldSource = !changed;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !ignoredOldSource) return NO;

    __block BOOL requestedPaint = NO;
    [remote videoEvent:documentID node:videoNode.unsignedLongLongValue source:@"/clip.mp4"
        kind:GustMediaEventTimeUpdate
        time:2 duration:7 paused:NO ended:NO ready:3 network:2 reply:^(BOOL changed) {
            requestedPaint = changed;
            dispatch_semaphore_signal(completed);
        }];
    if (!awaitSignal(completed, 10) || !requestedPaint) return NO;

    __block BOOL observedPlayback = NO;
    [remote renderHTML:html documentID:documentID documentURL:@"" csp:@"" cookies:@"" scriptsAllowed:YES stylesAllowed:YES resources:@[]
        width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)links;
            (void)timing;
            observedPlayback = !error && data.length == 200 * 100 * 4 &&
                [title isEqualToString:@"Video time verified"];
            dispatch_semaphore_signal(completed);
        }];
    return awaitSignal(completed, 10) && observedPlayback;
}

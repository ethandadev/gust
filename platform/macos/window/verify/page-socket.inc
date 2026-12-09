@interface GustPageSocketVerifier : GustBrowser
@property(copy) NSString *expectedTitle;
@property(copy) NSString *verificationError;
@property BOOL verified;
@end

@implementation GustPageSocketVerifier

- (void)render:(uint64_t)ticket {
    GustTab *tab = self.activeTab;
    NSXPCConnection *connection = [self rendererForTab:tab];
    __weak GustPageSocketVerifier *weakSelf = self;
    id<GustRenderer> remote = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            weakSelf.verificationError = error.localizedDescription;
        });
    }];
    [remote renderHTML:tab.page.body documentID:tab.navigation documentURL:tab.page.url csp:tab.page.csp cookies:@"" scriptsAllowed:YES stylesAllowed:YES
        resources:@[] width:200 height:100 scale:1 scrollY:0
        reply:^(NSData *data, NSArray *links, NSArray *timing, NSString *title, NSString *error) {
            (void)timing;
            dispatch_async(dispatch_get_main_queue(), ^{
                GustPageSocketVerifier *verifier = weakSelf;
                if (!verifier || verifier.renderTicket != ticket || verifier.renderer != connection) return;
                if (error || data.length != 200 * 100 * 4) {
                    verifier.verificationError = error ?: @"Invalid echo probe frame";
                    return;
                }
                if ([title isEqualToString:verifier.expectedTitle]) {
                    verifier.verified = YES;
                    return;
                }
                if ([title isEqualToString:@"Socket error"] || [title isEqualToString:@"Socket closed"]) {
                    verifier.verificationError = title;
                    return;
                }
                NSArray *tail = links.lastObject;
                if ([tail isKindOfClass:NSArray.class] && tail.count == 2 && [tail[0] isEqual:@"socket"]) {
                    [verifier handleSocketCommands:tail[1] tab:tab navigation:tab.navigation connection:connection];
                }
            });
        }];
}

@end

int gust_verify_page_socket(void) {
    @autoreleasepool {
        GustPageSocketVerifier *verifier = [[GustPageSocketVerifier alloc] init];
        GustTab *tab = [[GustTab alloc] init];
        tab.navigation = 1;
        tab.page = [[GustPage alloc] init];
        tab.page.url = @"https://echo.websocket.org/";
        verifier.activeTab = tab;
        verifier.navigation = tab.navigation;

        NSString *payload = [@"Gust WSS echo " stringByAppendingString:NSUUID.UUID.UUIDString];
        verifier.expectedTitle = payload;
        NSString *html = [NSString stringWithFormat:
            @"<!doctype html><title>Waiting for echo</title><script>"
             "const title = document.querySelector('title');"
             "const socket = new WebSocket('wss://echo.websocket.org/');"
             "const payload = '%@';"
             "socket.onopen = () => socket.send(payload);"
             "socket.onmessage = event => {"
             "  if (event.data === payload) { title.textContent = event.data; socket.close(); }"
             "};"
             "socket.onerror = () => { if (title.textContent !== payload) title.textContent = 'Socket error'; };"
             "socket.onclose = () => { if (title.textContent !== payload) title.textContent = 'Socket closed'; };"
             "</script>", payload];
        tab.page.body = [html dataUsingEncoding:NSUTF8StringEncoding];

        [verifier render:++verifier.renderTicket];
        uint64_t deadline = nowNS() + 15 * NSEC_PER_SEC;
        while (!verifier.verified && !verifier.verificationError && nowNS() < deadline) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
        }

        [verifier discardRenderer:verifier.renderer tab:tab];
        if (!verifier.verified) {
            NSString *reason = verifier.verificationError ?: @"Timed out waiting for the echoed text";
            fprintf(stderr, "Browser-owned WebSocket echo failed. %s\n", reason.UTF8String);
            return 1;
        }
        fprintf(stderr, "Browser-owned WebSocket echo verified.\n");
        return 0;
    }
}

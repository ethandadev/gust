@interface GustLiveImportVerifier : GustBrowser
@property(copy) NSString *verificationError;
@property BOOL requested;
@property BOOL verified;
@end

@implementation GustLiveImportVerifier

- (void)scheduleRender {
    [self render:++self.renderTicket];
}

- (void)render:(uint64_t)ticket {
    GustTab *tab = self.activeTab;
    NSXPCConnection *connection = [self rendererForTab:tab];
    __weak GustLiveImportVerifier *weakSelf = self;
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
                GustLiveImportVerifier *verifier = weakSelf;
                if (!verifier || verifier.renderTicket != ticket || verifier.renderer != connection) return;
                if (error || data.length != 200 * 100 * 4) {
                    verifier.verificationError = error ?: @"Invalid import probe frame";
                    return;
                }
                if (verifier.requested) {
                    if ([title isEqualToString:@"Imported square"]) verifier.verified = YES;
                    else verifier.verificationError = title ?: @"Missing import result";
                    return;
                }
                NSArray *batch = links.lastObject;
                NSArray *commands = [batch isKindOfClass:NSArray.class] && batch.count == 2 &&
                    [batch[0] isEqual:@"module"] ? batch[1] : nil;
                NSArray *command = [commands isKindOfClass:NSArray.class] && commands.count == 1 ?
                    commands.firstObject : nil;
                if (![title isEqualToString:@"Waiting for import"] ||
                    ![command isKindOfClass:NSArray.class] || command.count != 3 ||
                    ![command[2] isEqual:@"./modules/square.js"]) {
                    verifier.verificationError = @"Renderer did not request the expected module";
                    return;
                }
                verifier.requested = YES;
                [verifier consumePageCommands:links tab:tab navigation:tab.navigation connection:connection];
            });
        }];
}

@end

int gust_verify_live_import(void) {
    @autoreleasepool {
        GustLiveImportVerifier *verifier = [[GustLiveImportVerifier alloc] init];
        GustTab *tab = [[GustTab alloc] init];
        tab.navigation = 1;
        tab.page = [[GustPage alloc] init];
        tab.page.url = @"https://mdn.github.io/js-examples/module-examples/basic-modules/index.html";
        tab.page.body = [@"<!doctype html><title>Waiting for import</title><script>"
                         "const title = document.querySelector('title');"
                         "async function load() {"
                         "  const namespace = await import('./modules/square.js');"
                         "  title.textContent = 'Imported ' + namespace.name;"
                         "} load().catch(error => { title.textContent = 'Import failed: ' + error.message; });"
                         "</script>" dataUsingEncoding:NSUTF8StringEncoding];
        verifier.activeTab = tab;
        verifier.navigation = tab.navigation;
        verifier.page = tab.page;

        [verifier render:++verifier.renderTicket];
        uint64_t deadline = nowNS() + 15 * NSEC_PER_SEC;
        while (!verifier.verified && !verifier.verificationError && nowNS() < deadline) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
        }

        [verifier discardRenderer:verifier.renderer tab:tab];
        if (!verifier.verified) {
            NSString *reason = verifier.verificationError ?: [NSString stringWithFormat:
                @"Timed out waiting for the imported module (request: %@, pending: %lu).",
                verifier.requested ? @"received" : @"missing", (unsigned long)tab.moduleImports.count];
            fprintf(stderr, "Browser-owned HTTPS module import failed. %s\n", reason.UTF8String);
            return 1;
        }
        fprintf(stderr, "Browser-owned HTTPS module import verified (Imported square).\n");
        return 0;
    }
}

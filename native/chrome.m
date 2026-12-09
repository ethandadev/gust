#import "chrome.h"

@interface GustTabView : NSView
@property(nonatomic, weak) NSButton *selectButton;
@end

@implementation GustTabView
- (void)mouseDown:(NSEvent *)event {
    (void)event;
    [self.selectButton performClick:self];
}
@end

@interface GustChromeView ()
@property(nonatomic, readwrite) NSTextField *addressField;
@property(nonatomic, readwrite) NSButton *backButton;
@property(nonatomic, readwrite) NSButton *forwardButton;
@property(nonatomic, readwrite) NSButton *reloadButton;
@property(nonatomic, readwrite) NSButton *bookmarkButton;
@property(nonatomic, readwrite) NSButton *menuButton;
@property(nonatomic, readwrite) NSButton *newTabButton;
@property(nonatomic, strong) NSView *addressCapsule;
@property(nonatomic, strong) NSImageView *lockImage;
@property(nonatomic, strong) NSScrollView *tabScrollView;
@property(nonatomic, strong) NSMutableArray<NSView *> *tabViews;
@property(nonatomic, copy) NSArray<NSString *> *tabTitles;
@property(nonatomic) NSUInteger activeIndex;
@property(nonatomic) BOOL revealActiveTab;
@end

@implementation GustChromeView
- (BOOL)isFlipped { return YES; }

static NSImage *ChromeSymbol(NSString *symbol, NSString *label, CGFloat size) {
    NSImage *image = [NSImage imageWithSystemSymbolName:symbol accessibilityDescription:label];
    return [image imageWithSymbolConfiguration:[NSImageSymbolConfiguration configurationWithPointSize:size weight:NSFontWeightMedium]];
}

static NSButton *ChromeButton(NSString *symbol, NSString *label, CGFloat size) {
    NSButton *button = [NSButton buttonWithImage:ChromeSymbol(symbol, label, size) target:nil action:nil];
    button.bordered = NO;
    button.imagePosition = NSImageOnly;
    button.contentTintColor = NSColor.labelColor;
    button.toolTip = label;
    [button setAccessibilityLabel:label];
    [button setAccessibilityIdentifier:[@"chrome." stringByAppendingString:[[label lowercaseString] stringByReplacingOccurrencesOfString:@" " withString:@"-"]]];
    return button;
}

- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        _tabViews = [NSMutableArray array];
        _backButton = ChromeButton(@"chevron.left", @"Back", 12);
        _forwardButton = ChromeButton(@"chevron.right", @"Forward", 12);
        _reloadButton = ChromeButton(@"arrow.clockwise", @"Reload", 13);
        _bookmarkButton = ChromeButton(@"star", @"Bookmark", 13);
        _menuButton = ChromeButton(@"line.3.horizontal", @"Menu", 13);
        _newTabButton = ChromeButton(@"plus", @"New tab", 13);
        _tabScrollView = [[NSScrollView alloc] initWithFrame:NSZeroRect];
        _tabScrollView.drawsBackground = NO;
        _tabScrollView.hasHorizontalScroller = YES;
        _tabScrollView.scrollerStyle = NSScrollerStyleOverlay;
        _tabScrollView.autohidesScrollers = YES;
        _tabScrollView.horizontalScrollElasticity = NSScrollElasticityNone;
        _tabScrollView.documentView = [[NSView alloc] initWithFrame:NSZeroRect];
        [self addSubview:_tabScrollView];
        for (NSButton *button in @[_backButton, _forwardButton, _reloadButton, _menuButton, _newTabButton]) [self addSubview:button];
        _addressCapsule = [[NSView alloc] initWithFrame:NSZeroRect];
        _addressCapsule.wantsLayer = YES;
        _addressCapsule.layer.cornerRadius = 9;
        [self addSubview:_addressCapsule];
        _lockImage = [[NSImageView alloc] initWithFrame:NSZeroRect];
        _lockImage.image = ChromeSymbol(@"lock.fill", @"Secure connection", 11);
        _lockImage.contentTintColor = NSColor.secondaryLabelColor;
        _lockImage.hidden = YES;
        [_lockImage setAccessibilityLabel:@"Secure connection"];
        [_addressCapsule addSubview:_lockImage];
        _addressField = [[NSTextField alloc] initWithFrame:NSZeroRect];
        _addressField.bordered = NO;
        _addressField.drawsBackground = NO;
        _addressField.focusRingType = NSFocusRingTypeExterior;
        _addressField.font = [NSFont systemFontOfSize:13];
        _addressField.textColor = NSColor.labelColor;
        _addressField.placeholderString = @"Search or enter address";
        [_addressField setAccessibilityLabel:@"Address and search"];
        [_addressField setAccessibilityIdentifier:@"chrome.address"];
        [_addressCapsule addSubview:_addressField];
        [_addressCapsule addSubview:_bookmarkButton];
        [self updateColors];
    }
    return self;
}
- (void)setSecureConnection:(BOOL)secureConnection {
    if (_secureConnection == secureConnection) return;
    _secureConnection = secureConnection;
    self.lockImage.hidden = !secureConnection;
    [self setNeedsLayout:YES];
}
- (void)setBookmarked:(BOOL)bookmarked {
    if (_bookmarked == bookmarked) return;
    _bookmarked = bookmarked;
    NSString *label = bookmarked ? @"Remove bookmark" : @"Bookmark";
    self.bookmarkButton.image = ChromeSymbol(bookmarked ? @"star.fill" : @"star", label, 13);
    self.bookmarkButton.contentTintColor = bookmarked ? NSColor.controlAccentColor : NSColor.labelColor;
    self.bookmarkButton.toolTip = label;
    [self.bookmarkButton setAccessibilityLabel:label];
}
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; [self updateColors]; }
- (void)updateColors {
    BOOL dark = [self.effectiveAppearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]] == NSAppearanceNameDarkAqua;
    self.layer.backgroundColor = (dark ? [NSColor colorWithWhite:0.13 alpha:1] : [NSColor colorWithWhite:0.94 alpha:1]).CGColor;
    self.addressCapsule.layer.backgroundColor = (dark ? [NSColor colorWithWhite:0.22 alpha:1] : NSColor.whiteColor).CGColor;
    if (self.activeIndex < self.tabViews.count) {
        self.tabViews[self.activeIndex].layer.backgroundColor = self.addressCapsule.layer.backgroundColor;
    }
    [self setNeedsDisplay:YES];
}
- (void)drawRect:(NSRect)dirtyRect {
    [super drawRect:dirtyRect];
    [NSColor.separatorColor setFill];
    NSRectFill(NSMakeRect(0, self.bounds.size.height - 1, self.bounds.size.width, 1));
}
- (void)setTabs:(NSArray<NSString *> *)titles activeIndex:(NSUInteger)activeIndex {
    if (self.activeIndex == activeIndex && [self.tabTitles isEqualToArray:titles]) return;
    if (self.activeIndex != activeIndex || self.tabTitles.count != titles.count) self.revealActiveTab = YES;
    self.tabTitles = titles;
    self.activeIndex = activeIndex;
    for (NSView *view in self.tabViews) [view removeFromSuperview];
    [self.tabViews removeAllObjects];
    for (NSUInteger i = 0; i < titles.count; i++) {
        GustTabView *tab = [[GustTabView alloc] initWithFrame:NSZeroRect];
        BOOL selected = i == activeIndex;
        tab.wantsLayer = YES;
        tab.layer.cornerRadius = 8;
        if (selected) tab.layer.backgroundColor = self.addressCapsule.layer.backgroundColor;
        NSButton *select = [NSButton buttonWithTitle:titles[i].length ? titles[i] : @"New Tab" target:self action:@selector(selectTab:)];
        select.bordered = NO;
        select.alignment = NSTextAlignmentLeft;
        select.font = [NSFont systemFontOfSize:12 weight:selected ? NSFontWeightMedium : NSFontWeightRegular];
        select.tag = (NSInteger)i;
        select.lineBreakMode = NSLineBreakByTruncatingTail;
        [select setAccessibilityLabel:[NSString stringWithFormat:selected ? @"Selected tab, %@" : @"Tab, %@", select.title]];
        select.accessibilitySelected = selected;
        [select setAccessibilityIdentifier:[NSString stringWithFormat:@"chrome.tab.%lu", (unsigned long)i]];
        [tab addSubview:select];
        tab.selectButton = select;
        NSButton *close = ChromeButton(@"xmark", @"Close tab", 10);
        [close setAccessibilityLabel:[NSString stringWithFormat:@"Close tab, %@", select.title]];
        [close setAccessibilityIdentifier:[NSString stringWithFormat:@"chrome.tab.%lu.close", (unsigned long)i]];
        close.tag = (NSInteger)i;
        close.target = self;
        close.action = @selector(closeTab:);
        [tab addSubview:close];
        [self.tabScrollView.documentView addSubview:tab];
        [self.tabViews addObject:tab];
    }
    [self setNeedsLayout:YES];
}
- (void)selectTab:(NSButton *)sender { [self.delegate chromeView:self didSelectTabAtIndex:(NSUInteger)sender.tag]; }
- (void)closeTab:(NSButton *)sender { [self.delegate chromeView:self didCloseTabAtIndex:(NSUInteger)sender.tag]; }
- (void)layout {
    [super layout];
    CGFloat width = self.bounds.size.width;
    const CGFloat tabStart = 78;
    const CGFloat tabGap = 4;
    NSUInteger tabCount = self.tabViews.count;
    CGFloat availableWidth = MAX(0, width - tabStart - 39);
    CGFloat totalGap = tabCount > 0 ? tabGap * (tabCount - 1) : 0;
    CGFloat tabWidth = floor(MIN(190, MAX(90, (availableWidth - totalGap) / MAX((NSUInteger)1, tabCount))));
    CGFloat documentWidth = tabWidth * tabCount + totalGap;
    CGFloat visibleWidth = MIN(documentWidth, availableWidth);
    BOOL resized = self.tabScrollView.frame.size.width != visibleWidth;
    self.tabScrollView.frame = NSMakeRect(tabStart, 5, visibleWidth, 33);
    self.tabScrollView.documentView.frame = NSMakeRect(0, 0, documentWidth, 33);
    CGFloat x = 0;
    for (NSView *tab in self.tabViews) {
        tab.frame = NSMakeRect(x, 2, tabWidth, 29);
        tab.subviews[0].frame = NSMakeRect(10, 0, tabWidth - 38, 29);
        tab.subviews[1].frame = NSMakeRect(tabWidth - 34, 0, 34, 29);
        x += tabWidth + tabGap;
    }
    if ((resized || self.revealActiveTab) && self.activeIndex < tabCount) {
        [self.tabScrollView.documentView scrollRectToVisible:self.tabViews[self.activeIndex].frame];
    }
    self.revealActiveTab = NO;
    self.newTabButton.frame = NSMakeRect(tabStart + visibleWidth + 6, 9, 25, 25);
    self.backButton.frame = NSMakeRect(12, 49, 28, 28);
    self.forwardButton.frame = NSMakeRect(43, 49, 28, 28);
    self.reloadButton.frame = NSMakeRect(74, 49, 28, 28);
    self.menuButton.frame = NSMakeRect(width - 40, 49, 28, 28);
    self.addressCapsule.frame = NSMakeRect(112, 47, MAX(0, width - 160), 32);
    CGFloat capsuleWidth = self.addressCapsule.bounds.size.width;
    self.lockImage.frame = NSMakeRect(12, 10, 11, 12);
    CGFloat addressInset = self.secureConnection ? 31 : 12;
    self.addressField.frame = NSMakeRect(addressInset, 7, MAX(0, capsuleWidth - addressInset - 39), 19);
    self.bookmarkButton.frame = NSMakeRect(capsuleWidth - 32, 4, 24, 24);
}
@end

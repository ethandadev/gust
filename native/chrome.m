#import "chrome.h"
#import <QuartzCore/QuartzCore.h>

const CGFloat GustChromeHeight = 88;

// Layout metrics, in points.
static const CGFloat kStripHeight = 42;
static const CGFloat kToolbarHeight = 46;
static const CGFloat kTabHeight = 30;
static const CGFloat kTabTop = 6;
static const CGFloat kTabGap = 2;
static const CGFloat kTabMinWidth = 112;
static const CGFloat kTabMaxWidth = 232;
static const CGFloat kStripTrailing = 10;
static const CGFloat kButtonSize = 32;
static const CGFloat kPillHeight = 32;

#pragma mark - Helpers

static BOOL IsDark(NSAppearance *appearance) {
    return [appearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]]
        == NSAppearanceNameDarkAqua;
}
static NSColor *Dyn(NSColor *light, NSColor *dark) {
    return [NSColor colorWithName:nil dynamicProvider:^NSColor *(NSAppearance *appearance) {
        return IsDark(appearance) ? dark : light;
    }];
}
static NSColor *White(CGFloat white, CGFloat alpha) { return [NSColor colorWithWhite:white alpha:alpha]; }

static NSColor *StripColor(void) { return Dyn(White(0.89, 1), White(0.085, 1)); }
static NSColor *ToolbarColor(void) { return Dyn(White(0.975, 1), White(0.165, 1)); }
static NSColor *PillRestColor(void) { return Dyn(White(0, 0.055), White(1, 0.09)); }
static NSColor *PillHoverColor(void) { return Dyn(White(0, 0.085), White(1, 0.13)); }
static NSColor *PillFocusColor(void) { return Dyn(White(1, 1), White(0.095, 1)); }
static NSColor *TabHoverColor(void) { return Dyn(White(0, 0.07), White(1, 0.09)); }
static NSColor *HairlineColor(void) { return Dyn(White(0, 0.13), White(1, 0.10)); }
static NSColor *ButtonHoverColor(void) { return [NSColor.labelColor colorWithAlphaComponent:0.09]; }
static NSColor *ButtonPressColor(void) { return [NSColor.labelColor colorWithAlphaComponent:0.17]; }

static BOOL ReduceMotion(void) { return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion; }
static NSTimeInterval Dur(NSTimeInterval duration) { return ReduceMotion() ? 0 : duration; }
static CAMediaTimingFunction *EaseOut(void) {
    return [CAMediaTimingFunction functionWithControlPoints:0.2 :0.8 :0.2 :1.0];
}
static void Animate(NSTimeInterval duration, void (^changes)(void), void (^done)(void)) {
    [NSAnimationContext runAnimationGroup:^(NSAnimationContext *context) {
        context.duration = Dur(duration);
        context.timingFunction = EaseOut();
        context.allowsImplicitAnimation = YES;
        changes();
    } completionHandler:done];
}
static void SetFrame(NSView *view, NSRect frame, BOOL animated) {
    if (NSEqualRects(view.frame, frame)) return;
    if (animated) [view.animator setFrame:frame];
    else view.frame = frame;
}
static void SetAlpha(NSView *view, CGFloat alpha, BOOL animated) {
    if (view.alphaValue == alpha) return;
    if (animated) Animate(0.16, ^{ view.animator.alphaValue = alpha; }, nil);
    else view.alphaValue = alpha;
}

static NSImage *Symbol(NSString *name, NSString *label, CGFloat size, NSFontWeight weight) {
    NSImage *image = [NSImage imageWithSystemSymbolName:name accessibilityDescription:label];
    if (!image) image = [NSImage imageWithSystemSymbolName:@"questionmark" accessibilityDescription:label];
    return [image imageWithSymbolConfiguration:[NSImageSymbolConfiguration configurationWithPointSize:size
                                                                                              weight:weight]];
}

static NSString *HostOfURL(NSString *urlString) {
    if (!urlString.length) return nil;
    NSString *host = [NSURL URLWithString:urlString].host;
    if (!host.length) return urlString;
    if ([host hasPrefix:@"www."] && host.length > 4) host = [host substringFromIndex:4];
    return host;
}

// A little tile with the site's first letter: the placeholder for a favicon.
static NSImage *Monogram(NSString *host) {
    NSString *source = host.length ? host : @"?";
    NSUInteger hash = 5381;
    for (NSUInteger i = 0; i < source.length; i++) hash = hash * 33 + [source characterAtIndex:i];
    CGFloat hue = (CGFloat)(hash % 360) / 360.0;
    NSString *letter = @"•";
    for (NSUInteger i = 0; i < source.length; i++) {
        unichar c = [source characterAtIndex:i];
        if ([NSCharacterSet.alphanumericCharacterSet characterIsMember:c]) {
            letter = [[NSString stringWithCharacters:&c length:1] uppercaseString];
            break;
        }
    }
    NSImage *image = [NSImage imageWithSize:NSMakeSize(16, 16) flipped:NO
                             drawingHandler:^BOOL(NSRect rect) {
        BOOL dark = IsDark(NSAppearance.currentDrawingAppearance);
        NSColor *fill = [NSColor colorWithHue:hue saturation:dark ? 0.42 : 0.5 brightness:dark ? 0.62 : 0.72 alpha:1];
        [fill setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(rect, 0.5, 0.5) xRadius:4.5 yRadius:4.5] fill];
        NSDictionary *attributes = @{
            NSFontAttributeName: [NSFont systemFontOfSize:10 weight:NSFontWeightSemibold],
            NSForegroundColorAttributeName: NSColor.whiteColor,
        };
        NSSize size = [letter sizeWithAttributes:attributes];
        [letter drawAtPoint:NSMakePoint(NSMidX(rect) - size.width / 2, NSMidY(rect) - size.height / 2 + 0.25)
             withAttributes:attributes];
        return YES;
    }];
    image.accessibilityDescription = host;
    return image;
}

#pragma mark - Basic views

// A purely decorative rounded rect. Colors are NSColors resolved in -updateLayer,
// so light and dark mode follow the view's effective appearance.
@interface GustSurfaceView : NSView
@property(nonatomic, copy) NSColor *fillColor;
@property(nonatomic, copy) NSColor *borderColor;
@property(nonatomic) CGFloat borderWidth;
@property(nonatomic) CGFloat cornerRadius;
@end
@implementation GustSurfaceView
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        self.layer.cornerCurve = kCACornerCurveContinuous;
    }
    return self;
}
- (BOOL)isFlipped { return YES; }
- (BOOL)wantsUpdateLayer { return YES; }
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
- (void)updateLayer {
    self.layer.backgroundColor = self.fillColor.CGColor;
    self.layer.borderColor = self.borderColor.CGColor;
    self.layer.borderWidth = self.borderWidth;
    self.layer.cornerRadius = self.cornerRadius;
}
- (void)setFillColor:(NSColor *)color { _fillColor = [color copy]; self.needsDisplay = YES; }
- (void)setBorderColor:(NSColor *)color { _borderColor = [color copy]; self.needsDisplay = YES; }
- (void)setBorderWidth:(CGFloat)width { _borderWidth = width; self.needsDisplay = YES; }
- (void)setCornerRadius:(CGFloat)radius { _cornerRadius = radius; self.needsDisplay = YES; }
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; self.needsDisplay = YES; }
@end

@interface GustPassthroughImageView : NSImageView
@end
@implementation GustPassthroughImageView
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
- (BOOL)isAccessibilityElement { return NO; }
@end

@interface GustSpinnerView : NSView
@property(nonatomic) BOOL spinning;
@end
@implementation GustSpinnerView {
    CAShapeLayer *_track;
    CAShapeLayer *_arc;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        _track = [CAShapeLayer layer];
        _arc = [CAShapeLayer layer];
        for (CAShapeLayer *shape in @[_track, _arc]) {
            shape.fillColor = nil;
            shape.lineWidth = 2;
            shape.lineCap = kCALineCapRound;
            [self.layer addSublayer:shape];
        }
        _arc.strokeEnd = 0.28;
        [self updateColors];
    }
    return self;
}
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
- (BOOL)isAccessibilityElement { return NO; }
- (void)layout {
    [super layout];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    CGRect rect = CGRectInset(self.bounds, 1.5, 1.5);
    CGPathRef path = CGPathCreateWithEllipseInRect(rect, NULL);
    for (CAShapeLayer *shape in @[_track, _arc]) {
        shape.frame = self.bounds;
        shape.path = path;
    }
    CGPathRelease(path);
    [CATransaction commit];
}
- (void)updateColors {
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self->_track.strokeColor = [NSColor.tertiaryLabelColor colorWithAlphaComponent:0.5].CGColor;
        self->_arc.strokeColor = NSColor.controlAccentColor.CGColor;
    }];
}
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; [self updateColors]; }
- (void)viewDidMoveToWindow { [super viewDidMoveToWindow]; [self applySpin]; }
- (void)setSpinning:(BOOL)spinning { _spinning = spinning; [self applySpin]; }
- (void)applySpin {
    if (self.spinning && self.window && !ReduceMotion()) {
        if ([_arc animationForKey:@"spin"]) return;
        CABasicAnimation *spin = [CABasicAnimation animationWithKeyPath:@"transform.rotation.z"];
        spin.fromValue = @0;
        spin.toValue = @(-2 * M_PI);
        spin.duration = 0.9;
        spin.repeatCount = HUGE_VALF;
        [_arc addAnimation:spin forKey:@"spin"];
    } else {
        [_arc removeAnimationForKey:@"spin"];
    }
}
@end

#pragma mark - Tool button

@interface GustToolButton : NSButton
@property(nonatomic) CGFloat symbolSize;
@property(nonatomic, copy) NSColor *iconColor;
@property(nonatomic) CGFloat cornerRadius;
- (void)setSymbol:(NSString *)name label:(NSString *)label animated:(BOOL)animated;
- (void)bounce;
@property(nonatomic, readonly) NSImageView *iconView;
@end

@implementation GustToolButton {
    GustSurfaceView *_hover;
    GustSurfaceView *_press;
    NSImageView *_icon;
    NSTrackingArea *_tracking;
    BOOL _hovered;
    BOOL _pressed;
    NSString *_symbolName;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.bordered = NO;
        self.title = @"";
        self.imagePosition = NSNoImage;
        self.wantsLayer = YES;
        _symbolSize = 13;
        _cornerRadius = 8;
        _hover = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _hover.fillColor = ButtonHoverColor();
        _hover.cornerRadius = _cornerRadius;
        _hover.alphaValue = 0;
        _press = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _press.fillColor = ButtonPressColor();
        _press.cornerRadius = _cornerRadius;
        _press.alphaValue = 0;
        _icon = [[GustPassthroughImageView alloc] initWithFrame:NSZeroRect];
        _icon.imageScaling = NSImageScaleNone;
        _icon.wantsLayer = YES;
        _icon.contentTintColor = NSColor.labelColor;
        [self addSubview:_hover];
        [self addSubview:_press];
        [self addSubview:_icon];
    }
    return self;
}
- (NSImageView *)iconView { return _icon; }
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }
- (BOOL)mouseDownCanMoveWindow { return NO; }
- (NSView *)hitTest:(NSPoint)point {
    return [super hitTest:point] ? self : nil;
}
- (void)layout {
    [super layout];
    _hover.frame = self.bounds;
    _press.frame = self.bounds;
    _icon.frame = self.bounds;
}
- (void)setCornerRadius:(CGFloat)radius {
    _cornerRadius = radius;
    _hover.cornerRadius = radius;
    _press.cornerRadius = radius;
}
- (void)setIconColor:(NSColor *)color {
    _iconColor = [color copy];
    _icon.contentTintColor = color ?: NSColor.labelColor;
}
- (void)setSymbolSize:(CGFloat)size {
    _symbolSize = size;
    if (_symbolName) [self setSymbol:_symbolName label:self.accessibilityLabel animated:NO];
}
- (void)setSymbol:(NSString *)name label:(NSString *)label animated:(BOOL)animated {
    if (animated && !ReduceMotion() && self.window && ![name isEqualToString:_symbolName]) {
        CATransition *fade = [CATransition animation];
        fade.type = kCATransitionFade;
        fade.duration = 0.18;
        [_icon.layer addAnimation:fade forKey:@"swap"];
    }
    _symbolName = [name copy];
    _icon.image = Symbol(name, label, self.symbolSize, NSFontWeightMedium);
    [self setAccessibilityLabel:label];
}
- (void)bounce {
    if (ReduceMotion()) return;
    CAKeyframeAnimation *pulse = [CAKeyframeAnimation animationWithKeyPath:@"transform.scale"];
    pulse.values = @[@1, @1.3, @0.94, @1];
    pulse.keyTimes = @[@0, @0.35, @0.7, @1];
    pulse.duration = 0.34;
    pulse.timingFunctions = @[EaseOut(), EaseOut(), EaseOut()];
    [_icon.layer addAnimation:pulse forKey:@"bounce"];
}
- (void)updateVisualState {
    BOOL enabled = self.isEnabled;
    SetAlpha(_hover, (enabled && _hovered && !_pressed) ? 1 : 0, YES);
    SetAlpha(_press, (enabled && _pressed) ? 1 : 0, YES);
    _icon.alphaValue = enabled ? 1 : 0.32;
}
- (void)setEnabled:(BOOL)enabled {
    [super setEnabled:enabled];
    if (!enabled) { _hovered = NO; _pressed = NO; }
    [self updateVisualState];
}
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking) [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveInActiveApp | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)mouseEntered:(NSEvent *)event { (void)event; _hovered = YES; [self updateVisualState]; }
- (void)mouseExited:(NSEvent *)event { (void)event; _hovered = NO; [self updateVisualState]; }
- (void)viewDidHide { [super viewDidHide]; _hovered = NO; _pressed = NO; [self updateVisualState]; }
- (void)mouseDown:(NSEvent *)event {
    (void)event;
    if (!self.isEnabled) return;
    _pressed = YES;
    [self updateVisualState];
    BOOL inside = YES;
    while (YES) {
        NSEvent *next = [self.window nextEventMatchingMask:NSEventMaskLeftMouseUp | NSEventMaskLeftMouseDragged];
        NSPoint point = [self convertPoint:next.locationInWindow fromView:nil];
        inside = NSPointInRect(point, self.bounds);
        BOOL wasPressed = _pressed;
        _pressed = inside && next.type != NSEventTypeLeftMouseUp;
        if (wasPressed != _pressed) [self updateVisualState];
        if (next.type == NSEventTypeLeftMouseUp) break;
    }
    _pressed = NO;
    _hovered = inside;
    [self updateVisualState];
    if (inside) [self sendAction:self.action to:self.target];
}
- (BOOL)accessibilityPerformPress {
    if (!self.isEnabled) return NO;
    return [self sendAction:self.action to:self.target];
}
- (void)drawFocusRingMask {
    [[NSBezierPath bezierPathWithRoundedRect:self.bounds xRadius:_cornerRadius yRadius:_cornerRadius] fill];
}
- (NSRect)focusRingMaskBounds { return self.bounds; }
@end

static GustToolButton *MakeToolButton(NSString *symbol, NSString *label, NSString *identifier, CGFloat size) {
    GustToolButton *button = [[GustToolButton alloc] initWithFrame:NSMakeRect(0, 0, kButtonSize, kButtonSize)];
    button.symbolSize = size;
    [button setSymbol:symbol label:label animated:NO];
    button.toolTip = label;
    [button setAccessibilityIdentifier:identifier];
    return button;
}

#pragma mark - Custom text field

// Field editor with Gust's selection and caret colors.
@interface GustFieldEditor : NSTextView
@end
@implementation GustFieldEditor
- (instancetype)init {
    if ((self = [super initWithFrame:NSMakeRect(0, 0, 100, 20)])) {
        self.fieldEditor = YES;
        self.richText = NO;
        self.importsGraphics = NO;
        self.allowsUndo = YES;
        self.drawsBackground = NO;
        self.insertionPointColor = NSColor.controlAccentColor;
        self.selectedTextAttributes = @{
            NSBackgroundColorAttributeName: [NSColor.controlAccentColor colorWithAlphaComponent:0.28],
            NSForegroundColorAttributeName: NSColor.labelColor,
        };
        self.automaticQuoteSubstitutionEnabled = NO;
        self.automaticDashSubstitutionEnabled = NO;
        self.automaticTextReplacementEnabled = NO;
        self.automaticSpellingCorrectionEnabled = NO;
        self.continuousSpellCheckingEnabled = NO;
    }
    return self;
}
@end

@interface GustTextFieldCell : NSTextFieldCell
@end
@implementation GustTextFieldCell
- (NSRect)gustCenteredRect:(NSRect)rect {
    CGFloat height = MIN(rect.size.height, ceil([self cellSizeForBounds:rect].height));
    return NSMakeRect(rect.origin.x, rect.origin.y + floor((rect.size.height - height) / 2), rect.size.width, height);
}
- (NSRect)drawingRectForBounds:(NSRect)rect { return [self gustCenteredRect:[super drawingRectForBounds:rect]]; }
- (NSRect)titleRectForBounds:(NSRect)rect { return [self gustCenteredRect:[super titleRectForBounds:rect]]; }
- (NSTextView *)fieldEditorForView:(NSView *)view {
    (void)view;
    static GustFieldEditor *editor;
    if (!editor) editor = [[GustFieldEditor alloc] init];
    return editor;
}
@end

@implementation GustTextField {
    NSString *_plain;
    BOOL _applyingStyle;
}
+ (Class)cellClass { return GustTextFieldCell.class; }
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.bordered = NO;
        self.bezeled = NO;
        self.drawsBackground = NO;
        self.focusRingType = NSFocusRingTypeNone;
        self.font = [NSFont systemFontOfSize:13];
        self.textColor = NSColor.labelColor;
        self.lineBreakMode = NSLineBreakByTruncatingTail;
        self.usesSingleLineMode = YES;
        self.cell.scrollable = YES;
        _plain = @"";
    }
    return self;
}
- (NSString *)committedValue { return _plain; }
- (void)setPlaceholderString:(NSString *)placeholder {
    [super setPlaceholderString:placeholder];
    if (!placeholder) return;
    self.placeholderAttributedString = [[NSAttributedString alloc] initWithString:placeholder attributes:@{
        NSForegroundColorAttributeName: NSColor.placeholderTextColor,
        NSFontAttributeName: self.font ?: [NSFont systemFontOfSize:13],
    }];
}
- (NSAttributedString *)styledURL:(NSString *)value {
    NSFont *font = self.font ?: [NSFont systemFontOfSize:13];
    NSMutableParagraphStyle *style = [[NSMutableParagraphStyle alloc] init];
    style.lineBreakMode = NSLineBreakByTruncatingTail;
    NSMutableAttributedString *string = [[NSMutableAttributedString alloc] initWithString:value attributes:@{
        NSFontAttributeName: font,
        NSForegroundColorAttributeName: NSColor.secondaryLabelColor,
        NSParagraphStyleAttributeName: style,
    }];
    NSRange scheme = [value rangeOfString:@"://"];
    NSString *host = [NSURL URLWithString:value].host;
    if (scheme.location != NSNotFound && host.length) {
        NSRange hostRange = [value rangeOfString:host options:0
            range:NSMakeRange(NSMaxRange(scheme), value.length - NSMaxRange(scheme))];
        if (hostRange.location != NSNotFound) {
            [string addAttribute:NSForegroundColorAttributeName value:NSColor.labelColor range:hostRange];
        }
    }
    return string;
}
- (void)restyle {
    if (_applyingStyle) return;
    _applyingStyle = YES;
    if (self.dimsURLPath && !self.currentEditor && _plain.length) {
        [super setAttributedStringValue:[self styledURL:_plain]];
    } else {
        [super setStringValue:_plain];
    }
    _applyingStyle = NO;
}
- (void)setStringValue:(NSString *)value {
    _plain = [value copy] ?: @"";
    if (self.currentEditor) [super setStringValue:_plain];
    else [self restyle];
}
- (void)setDimsURLPath:(BOOL)dims { _dimsURLPath = dims; [self restyle]; }
- (void)revertToCommittedValue {
    [super setStringValue:_plain];
    NSText *editor = self.currentEditor;
    if (editor) editor.selectedRange = NSMakeRange(0, _plain.length);
}
- (BOOL)becomeFirstResponder {
    // Plain text while editing so the editor never inherits the dimmed styling.
    if (!self.currentEditor && self.dimsURLPath) [super setStringValue:_plain];
    BOOL accepted = [super becomeFirstResponder];
    if (accepted && self.focusHandler) self.focusHandler(YES);
    return accepted;
}
- (void)textDidEndEditing:(NSNotification *)notification {
    NSString *edited = [super stringValue];
    [super textDidEndEditing:notification];
    // Keep what was typed (the owner may replace it after navigating).
    _plain = [edited copy] ?: @"";
    [self restyle];
    if (self.focusHandler) self.focusHandler(NO);
}
- (void)selectText:(id)sender {
    [super selectText:sender];
    // Re-selecting while already editing ends and restarts editing; make sure
    // owners still see the field as focused.
    if (self.currentEditor && self.focusHandler) self.focusHandler(YES);
}
- (void)mouseDown:(NSEvent *)event {
    if (!self.currentEditor && self.isEnabled) {
        [self.window makeFirstResponder:self];
        [self selectText:nil];
        return;
    }
    [super mouseDown:event];
}
@end

#pragma mark - Page form field overlay

static const CGFloat kPageFieldInset = 8;

static NSRect PageFieldRect(NSTextFieldCell *cell, NSRect rect) {
    rect = NSInsetRect(rect, kPageFieldInset, 0);
    CGFloat height = MIN(rect.size.height, ceil([cell cellSizeForBounds:rect].height));
    return NSMakeRect(rect.origin.x, rect.origin.y + floor((rect.size.height - height) / 2),
                      rect.size.width, height);
}
static void StylePageFieldEditor(NSText *text) {
    if (![text isKindOfClass:NSTextView.class]) return;
    NSTextView *view = (NSTextView *)text;
    view.insertionPointColor = NSColor.controlAccentColor;
    view.selectedTextAttributes = @{
        NSBackgroundColorAttributeName: [NSColor.controlAccentColor colorWithAlphaComponent:0.28],
        NSForegroundColorAttributeName: NSColor.blackColor,
    };
    view.drawsBackground = NO;
}

@interface GustPageFieldCell : NSTextFieldCell
@end
@implementation GustPageFieldCell
- (void)editWithFrame:(NSRect)rect inView:(NSView *)view editor:(NSText *)editor delegate:(id)delegate event:(NSEvent *)event {
    [super editWithFrame:PageFieldRect(self, rect) inView:view editor:editor delegate:delegate event:event];
}
- (void)selectWithFrame:(NSRect)rect inView:(NSView *)view editor:(NSText *)editor delegate:(id)delegate
                  start:(NSInteger)start length:(NSInteger)length {
    [super selectWithFrame:PageFieldRect(self, rect) inView:view editor:editor delegate:delegate start:start length:length];
}
- (NSRect)drawingRectForBounds:(NSRect)rect { return PageFieldRect(self, [super drawingRectForBounds:rect]); }
- (NSRect)titleRectForBounds:(NSRect)rect { return PageFieldRect(self, [super titleRectForBounds:rect]); }
- (NSText *)setUpFieldEditorAttributes:(NSText *)text {
    text = [super setUpFieldEditorAttributes:text];
    StylePageFieldEditor(text);
    return text;
}
@end

@interface GustPageSecureFieldCell : NSSecureTextFieldCell
@end
@implementation GustPageSecureFieldCell
- (void)editWithFrame:(NSRect)rect inView:(NSView *)view editor:(NSText *)editor delegate:(id)delegate event:(NSEvent *)event {
    [super editWithFrame:PageFieldRect(self, rect) inView:view editor:editor delegate:delegate event:event];
}
- (void)selectWithFrame:(NSRect)rect inView:(NSView *)view editor:(NSText *)editor delegate:(id)delegate
                  start:(NSInteger)start length:(NSInteger)length {
    [super selectWithFrame:PageFieldRect(self, rect) inView:view editor:editor delegate:delegate start:start length:length];
}
- (NSRect)drawingRectForBounds:(NSRect)rect { return PageFieldRect(self, [super drawingRectForBounds:rect]); }
- (NSRect)titleRectForBounds:(NSRect)rect { return PageFieldRect(self, [super titleRectForBounds:rect]); }
- (NSText *)setUpFieldEditorAttributes:(NSText *)text {
    text = [super setUpFieldEditorAttributes:text];
    StylePageFieldEditor(text);
    return text;
}
@end

// Focus ring layer shared by both page field classes.
static CALayer *AttachPageFieldRing(NSView *field) {
    field.wantsLayer = YES;
    CALayer *ring = [CALayer layer];
    ring.borderWidth = 2;
    ring.cornerRadius = 4;
    ring.opacity = 0;
    ring.frame = field.bounds;
    [field.effectiveAppearance performAsCurrentDrawingAppearance:^{
        ring.borderColor = NSColor.controlAccentColor.CGColor;
    }];
    [field.layer addSublayer:ring];
    return ring;
}
static void FadeInPageFieldRing(CALayer *ring) {
    CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
    fade.fromValue = @0;
    fade.toValue = @1;
    fade.duration = Dur(0.16);
    fade.timingFunction = EaseOut();
    ring.opacity = 1;
    [ring addAnimation:fade forKey:@"fade"];
}
static void ResizePageFieldRing(CALayer *ring, NSView *field) {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    ring.frame = field.bounds;
    [CATransaction commit];
}

@interface GustPageTextField : NSTextField
@end
@implementation GustPageTextField {
    CALayer *_ring;
}
+ (Class)cellClass { return GustPageFieldCell.class; }
- (void)setFrame:(NSRect)frame { [super setFrame:frame]; if (_ring) ResizePageFieldRing(_ring, self); }
- (void)viewDidMoveToWindow {
    [super viewDidMoveToWindow];
    if (self.window && !_ring) { _ring = AttachPageFieldRing(self); FadeInPageFieldRing(_ring); }
}
@end

@interface GustPageSecureTextField : NSSecureTextField
@end
@implementation GustPageSecureTextField {
    CALayer *_ring;
}
+ (Class)cellClass { return GustPageSecureFieldCell.class; }
- (void)setFrame:(NSRect)frame { [super setFrame:frame]; if (_ring) ResizePageFieldRing(_ring, self); }
- (void)viewDidMoveToWindow {
    [super viewDidMoveToWindow];
    if (self.window && !_ring) { _ring = AttachPageFieldRing(self); FadeInPageFieldRing(_ring); }
}
@end

NSTextField *GustMakePageFieldEditor(BOOL password) {
    NSTextField *field = password ? [[GustPageSecureTextField alloc] initWithFrame:NSZeroRect]
                                  : [[GustPageTextField alloc] initWithFrame:NSZeroRect];
    field.appearance = [NSAppearance appearanceNamed:NSAppearanceNameAqua];
    field.bordered = NO;
    field.bezeled = NO;
    field.drawsBackground = NO;
    field.focusRingType = NSFocusRingTypeNone;
    field.font = [NSFont systemFontOfSize:16];
    field.textColor = NSColor.blackColor;
    field.lineBreakMode = NSLineBreakByClipping;
    field.cell.usesSingleLineMode = YES;
    field.cell.scrollable = YES;
    field.placeholderAttributedString = nil;
    return field;
}

#pragma mark - Pill field

@implementation GustPillField {
    GustSurfaceView *_rest;
    GustSurfaceView *_hover;
    GustSurfaceView *_focusFill;
    GustSurfaceView *_ring;
    GustTextField *_field;
    NSTrackingArea *_tracking;
    BOOL _hovered;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        _leftInset = 12;
        _rightInset = 12;
        _rest = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _rest.fillColor = PillRestColor();
        _hover = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _hover.fillColor = PillHoverColor();
        _hover.alphaValue = 0;
        _focusFill = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _focusFill.fillColor = PillFocusColor();
        _focusFill.alphaValue = 0;
        _ring = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _ring.borderColor = NSColor.controlAccentColor;
        _ring.borderWidth = 2;
        _ring.alphaValue = 0;
        for (GustSurfaceView *surface in @[_rest, _hover, _focusFill, _ring]) [self addSubview:surface];
        _field = [[GustTextField alloc] initWithFrame:NSZeroRect];
        [self addSubview:_field];
        __weak GustPillField *weakSelf = self;
        _field.focusHandler = ^(BOOL focused) { [weakSelf setFocused:focused]; };
    }
    return self;
}
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }
- (BOOL)mouseDownCanMoveWindow { return NO; }
- (GustTextField *)textField { return _field; }
- (NSString *)placeholder { return _field.placeholderString; }
- (void)setPlaceholder:(NSString *)placeholder { _field.placeholderString = placeholder; }
- (void)setLeftInset:(CGFloat)inset { _leftInset = inset; [self setNeedsLayout:YES]; }
- (void)setRightInset:(CGFloat)inset { _rightInset = inset; [self setNeedsLayout:YES]; }
- (void)layout {
    [super layout];
    CGFloat radius = self.bounds.size.height / 2;
    for (GustSurfaceView *surface in @[_rest, _hover, _focusFill, _ring]) {
        surface.frame = self.bounds;
        surface.cornerRadius = radius;
    }
    CGFloat height = ceil(_field.intrinsicContentSize.height);
    _field.frame = NSMakeRect(_leftInset, floor((self.bounds.size.height - height) / 2),
                              MAX(0, self.bounds.size.width - _leftInset - _rightInset), height);
}
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking) [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveInActiveApp | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)updateHover {
    SetAlpha(_hover, (_hovered && !_focused) ? 1 : 0, YES);
}
- (void)mouseEntered:(NSEvent *)event { (void)event; _hovered = YES; [self updateHover]; }
- (void)mouseExited:(NSEvent *)event { (void)event; _hovered = NO; [self updateHover]; }
- (void)mouseDown:(NSEvent *)event {
    (void)event;
    [self.window makeFirstResponder:_field];
    [_field selectText:nil];
}
- (void)setFocused:(BOOL)focused {
    if (_focused == focused) return;
    _focused = focused;
    Animate(0.18, ^{
        self->_focusFill.animator.alphaValue = focused ? 1 : 0;
        self->_ring.animator.alphaValue = focused ? 1 : 0;
        self->_rest.animator.alphaValue = focused ? 0 : 1;
    }, nil);
    [self updateHover];
    if (focused && !ReduceMotion()) {
        // The ring eases in from slightly larger than the pill.
        CABasicAnimation *grow = [CABasicAnimation animationWithKeyPath:@"transform.scale"];
        grow.fromValue = @1.012;
        grow.toValue = @1;
        grow.duration = 0.2;
        grow.timingFunction = EaseOut();
        [self.layer addAnimation:grow forKey:@"focus"];
    }
}
- (BOOL)isAccessibilityElement { return NO; }
@end

#pragma mark - Progress bar

// Thin determinate-looking progress along the bottom of the address pill.
@interface GustProgressView : NSView
- (void)start;
- (void)finish;
@end
@implementation GustProgressView {
    CALayer *_container;
    CALayer *_tint;
    CALayer *_bar;
    NSUInteger _generation;
    BOOL _running;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        self.layer.masksToBounds = YES;
        self.layer.cornerCurve = kCACornerCurveContinuous;
        _container = [CALayer layer];
        _container.anchorPoint = CGPointMake(0, 0.5);
        _container.opacity = 0;
        _tint = [CALayer layer];
        _bar = [CALayer layer];
        [_container addSublayer:_tint];
        [_container addSublayer:_bar];
        [self.layer addSublayer:_container];
        [self updateColors];
    }
    return self;
}
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
- (BOOL)isAccessibilityElement { return NO; }
- (void)updateColors {
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self->_tint.backgroundColor = [NSColor.controlAccentColor colorWithAlphaComponent:0.14].CGColor;
        self->_bar.backgroundColor = NSColor.controlAccentColor.CGColor;
    }];
}
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; [self updateColors]; }
- (void)layout {
    [super layout];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.cornerRadius = self.bounds.size.height / 2;
    _container.bounds = CGRectMake(0, 0, self.bounds.size.width, self.bounds.size.height);
    _container.position = CGPointMake(0, self.bounds.size.height / 2);
    _tint.frame = _container.bounds;
    _bar.frame = CGRectMake(0, 0, self.bounds.size.width, 2.5);
    [CATransaction commit];
}
- (void)setScale:(CGFloat)scale {
    [_container setValue:@(scale) forKeyPath:@"transform.scale.x"];
}
- (void)start {
    _generation++;
    _running = YES;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    [_container removeAllAnimations];
    _container.opacity = 1;
    [self setScale:0.0001];
    [CATransaction commit];
    if (ReduceMotion()) { [CATransaction begin]; [CATransaction setDisableActions:YES]; [self setScale:0.5]; [CATransaction commit]; return; }
    CABasicAnimation *grow = [CABasicAnimation animationWithKeyPath:@"transform.scale.x"];
    grow.fromValue = @0.0001;
    grow.toValue = @0.88;
    grow.duration = 12;
    grow.timingFunction = [CAMediaTimingFunction functionWithControlPoints:0.05 :0.7 :0.2 :1];
    [self setScale:0.88];
    [_container addAnimation:grow forKey:@"grow"];
}
- (void)finish {
    if (!_running) return;
    _running = NO;
    NSUInteger generation = ++_generation;
    CALayer *presentation = _container.presentationLayer ?: _container;
    CGFloat current = [[presentation valueForKeyPath:@"transform.scale.x"] doubleValue];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    [_container removeAllAnimations];
    [self setScale:current];
    [CATransaction commit];
    CALayer *container = _container;
    [CATransaction begin];
    [CATransaction setAnimationDuration:Dur(0.22)];
    [CATransaction setAnimationTimingFunction:EaseOut()];
    [CATransaction setCompletionBlock:^{
        if (generation != self->_generation) return;
        [CATransaction begin];
        [CATransaction setAnimationDuration:Dur(0.3)];
        [CATransaction setCompletionBlock:^{
            if (generation != self->_generation) return;
            [CATransaction begin];
            [CATransaction setDisableActions:YES];
            [self setScale:0.0001];
            [CATransaction commit];
        }];
        container.opacity = 0;
        [CATransaction commit];
    }];
    [self setScale:1];
    [CATransaction commit];
}
@end

#pragma mark - Downloads model

typedef NS_ENUM(NSInteger, GustDownloadsChange) {
    GustDownloadsChangeAdded,
    GustDownloadsChangeUpdated,
    GustDownloadsChangeFinished,
    GustDownloadsChangeFailed,
    GustDownloadsChangeRemoved,
};

// A row the user can still act on while it transfers.
static BOOL EntryIsActive(GustDownloadEntry *entry) {
    return entry.state == GustDownloadEntryStateInProgress || entry.state == GustDownloadEntryStateQueued;
}
// What -clearFinished removes: nothing that is running or can be resumed.
static BOOL EntryIsFinished(GustDownloadEntry *entry) {
    return entry.state == GustDownloadEntryStateCompleted || entry.state == GustDownloadEntryStateFailed ||
           entry.state == GustDownloadEntryStateCancelled;
}

@implementation GustDownloadEntry
- (instancetype)init {
    if ((self = [super init])) {
        _identifier = NSUUID.UUID.UUIDString;
        _filename = @"";
        _bytesTotal = -1;
        _etaSeconds = -1;
    }
    return self;
}
@end

@interface GustDownloadsController ()
@property(nonatomic, strong) NSMutableArray<GustDownloadEntry *> *storage;
@property(nonatomic, copy) void (^changeHandler)(GustDownloadEntry *entry, GustDownloadsChange change);
@end
@implementation GustDownloadsController
- (instancetype)init {
    if ((self = [super init])) {
        _storage = [NSMutableArray array];
        _opensPanelWhenAdded = YES;
        _showsToasts = YES;
    }
    return self;
}
- (NSArray<GustDownloadEntry *> *)items { return [self.storage copy]; }
- (GustDownloadEntry *)entryWithIdentifier:(NSString *)identifier {
    for (GustDownloadEntry *item in self.storage) if ([item.identifier isEqualToString:identifier]) return item;
    return nil;
}
- (void)notify:(GustDownloadEntry *)entry change:(GustDownloadsChange)change {
    if (self.changeHandler) self.changeHandler(entry, change);
}
- (void)addDownload:(GustDownloadEntry *)item {
    if (!item || [self entryWithIdentifier:item.identifier]) return;
    [self.storage insertObject:item atIndex:0];
    [self notify:item change:GustDownloadsChangeAdded];
}
- (void)updateDownload:(NSString *)identifier bytesReceived:(int64_t)received total:(int64_t)total {
    [self updateDownload:identifier bytesReceived:received total:total bytesPerSecond:0 eta:-1];
}
- (void)updateDownload:(NSString *)identifier bytesReceived:(int64_t)received total:(int64_t)total
         bytesPerSecond:(double)speed eta:(double)eta {
    GustDownloadEntry *item = [self entryWithIdentifier:identifier];
    if (!item) return;
    item.bytesReceived = received;
    item.bytesTotal = total;
    item.bytesPerSecond = speed;
    item.etaSeconds = eta;
    [self notify:item change:GustDownloadsChangeUpdated];
}
- (void)setDownload:(NSString *)identifier state:(GustDownloadEntryState)state {
    GustDownloadEntry *item = [self entryWithIdentifier:identifier];
    if (!item) return;
    item.state = state;
    if (state != GustDownloadEntryStateInProgress) { item.bytesPerSecond = 0; item.etaSeconds = -1; }
    if (state == GustDownloadEntryStateInProgress || state == GustDownloadEntryStateQueued) item.errorMessage = nil;
    [self notify:item change:GustDownloadsChangeUpdated];
}
- (void)finishDownload:(NSString *)identifier fileURL:(NSURL *)fileURL {
    GustDownloadEntry *item = [self entryWithIdentifier:identifier];
    if (!item) return;
    if (fileURL) item.fileURL = fileURL;
    if (item.bytesTotal < 0) item.bytesTotal = item.bytesReceived;
    else item.bytesReceived = item.bytesTotal;
    item.bytesPerSecond = 0;
    item.etaSeconds = -1;
    item.state = GustDownloadEntryStateCompleted;
    [self notify:item change:GustDownloadsChangeFinished];
}
- (void)failDownload:(NSString *)identifier message:(NSString *)message {
    GustDownloadEntry *item = [self entryWithIdentifier:identifier];
    if (!item) return;
    item.state = GustDownloadEntryStateFailed;
    item.bytesPerSecond = 0;
    item.etaSeconds = -1;
    item.errorMessage = message ?: @"Download failed";
    [self notify:item change:GustDownloadsChangeFailed];
}
- (void)markCancelled:(NSString *)identifier {
    GustDownloadEntry *item = [self entryWithIdentifier:identifier];
    if (!item) return;
    item.state = GustDownloadEntryStateCancelled;
    item.bytesPerSecond = 0;
    item.etaSeconds = -1;
    [self notify:item change:GustDownloadsChangeUpdated];
}
- (void)removeDownload:(NSString *)identifier {
    GustDownloadEntry *item = [self entryWithIdentifier:identifier];
    if (!item) return;
    [self.storage removeObject:item];
    [self notify:item change:GustDownloadsChangeRemoved];
}
- (void)clearFinished {
    NSIndexSet *finished = [self.storage indexesOfObjectsPassingTest:^BOOL(GustDownloadEntry *item, NSUInteger i, BOOL *stop) {
        (void)i; (void)stop;
        return EntryIsFinished(item);
    }];
    if (!finished.count) return;
    [self.storage removeObjectsAtIndexes:finished];
    [self notify:nil change:GustDownloadsChangeRemoved];
}
- (void)itemDidChange:(GustDownloadEntry *)item { [self notify:item change:GustDownloadsChangeUpdated]; }
@end

#pragma mark - Downloads UI

// Arrow icon with an aggregate progress ring.
@interface GustDownloadsButton : GustToolButton
@property(nonatomic) double progress;  // 0...1, negative for none
@property(nonatomic) BOOL indeterminate;
@end
@implementation GustDownloadsButton {
    CAShapeLayer *_track;
    CAShapeLayer *_arc;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        _track = [CAShapeLayer layer];
        _arc = [CAShapeLayer layer];
        for (CAShapeLayer *shape in @[_track, _arc]) {
            shape.fillColor = nil;
            shape.lineWidth = 2;
            shape.lineCap = kCALineCapRound;
            shape.opacity = 0;
            [self.layer addSublayer:shape];
        }
        _arc.strokeEnd = 0;
        _progress = -1;
        [self updateColors];
    }
    return self;
}
- (void)updateColors {
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self->_track.strokeColor = [NSColor.labelColor colorWithAlphaComponent:0.16].CGColor;
        self->_arc.strokeColor = NSColor.controlAccentColor.CGColor;
    }];
}
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; [self updateColors]; }
- (void)layout {
    [super layout];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    CGRect ring = CGRectMake(0, 0, 24, 24);
    CGPoint center = CGPointMake(NSMidX(self.bounds), NSMidY(self.bounds));
    // Start the arc at 12 o'clock and run clockwise.
    CGAffineTransform rotate = CGAffineTransformMakeRotation(-M_PI_2);
    CGPathRef path = CGPathCreateWithEllipseInRect(CGRectInset(ring, 1, 1), NULL);
    for (CAShapeLayer *shape in @[_track, _arc]) {
        shape.bounds = ring;
        shape.position = center;
        shape.path = path;
        shape.affineTransform = rotate;
    }
    CGPathRelease(path);
    [CATransaction commit];
}
- (void)applyRing {
    BOOL active = self.progress >= 0 || self.indeterminate;
    [CATransaction begin];
    [CATransaction setAnimationDuration:Dur(0.25)];
    _track.opacity = active ? 1 : 0;
    _arc.opacity = active ? 1 : 0;
    _arc.strokeEnd = self.indeterminate ? 0.25 : MAX(0.02, MIN(1, self.progress));
    [CATransaction commit];
    if (self.indeterminate && !ReduceMotion()) {
        if (![_arc animationForKey:@"spin"]) {
            CABasicAnimation *spin = [CABasicAnimation animationWithKeyPath:@"transform.rotation.z"];
            spin.fromValue = @(-M_PI_2);
            spin.toValue = @(-M_PI_2 + 2 * M_PI);
            spin.duration = 1.1;
            spin.repeatCount = HUGE_VALF;
            [_arc addAnimation:spin forKey:@"spin"];
        }
    } else {
        [_arc removeAnimationForKey:@"spin"];
    }
}
- (void)setProgress:(double)progress { _progress = progress; [self applyRing]; }
- (void)setIndeterminate:(BOOL)indeterminate { _indeterminate = indeterminate; [self applyRing]; }
- (void)viewDidMoveToWindow { [super viewDidMoveToWindow]; [self applyRing]; }
@end

static NSString *ByteString(int64_t bytes) {
    return [NSByteCountFormatter stringFromByteCount:MAX(0, bytes) countStyle:NSByteCountFormatterCountStyleFile];
}

static NSString *EtaString(double seconds) {
    if (seconds < 0) return nil;
    long total = (long)ceil(seconds);
    if (total < 60) return [NSString stringWithFormat:@"%lds left", MAX(1L, total)];
    if (total < 3600) return [NSString stringWithFormat:@"%ldm left", (total + 30) / 60];
    return [NSString stringWithFormat:@"%ldh %ldm left", total / 3600, ((total % 3600) + 30) / 60];
}

static NSString *EntryDisplayName(GustDownloadEntry *item) {
    if (item.filename.length) return item.filename;
    NSString *last = item.sourceURL.lastPathComponent;
    return last.length && ![last isEqualToString:@"/"] ? last : @"Download";
}

// The file's own icon once it exists (apps, disk images and documents can carry their own),
// otherwise the system icon for its extension.
static NSImage *IconForEntry(GustDownloadEntry *item, NSString **key) {
    NSString *path = item.fileURL.path;
    if (item.state == GustDownloadEntryStateCompleted && path.length &&
        [NSFileManager.defaultManager fileExistsAtPath:path]) {
        if (key) *key = [@"file:" stringByAppendingString:path];
        return [NSWorkspace.sharedWorkspace iconForFile:path];
    }
    NSString *extension = item.filename.pathExtension;
    if (key) *key = [@"type:" stringByAppendingString:extension ?: @""];
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    return [NSWorkspace.sharedWorkspace iconForFileType:extension.length ? extension : @"public.data"];
#pragma clang diagnostic pop
}

@class GustDownloadRow;
@protocol GustDownloadRowDelegate <NSObject>
- (void)downloadRow:(GustDownloadRow *)row perform:(NSString *)action;
@end

@interface GustDownloadRow : NSView
@property(nonatomic, strong) GustDownloadEntry *item;
@property(nonatomic, weak) id<GustDownloadRowDelegate> owner;
- (void)refresh;
@end
@implementation GustDownloadRow {
    GustSurfaceView *_hover;
    GustSurfaceView *_warning;
    GustSurfaceView *_track;
    GustSurfaceView *_fill;
    NSImageView *_icon;
    NSImageView *_badge;
    NSTextField *_name;
    NSTextField *_detail;
    GustToolButton *_primary;
    GustToolButton *_secondary;
    NSTrackingArea *_tracking;
    NSString *_primaryAction;
    NSString *_secondaryAction;
    NSString *_iconKey;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        _hover = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _hover.fillColor = TabHoverColor();
        _hover.cornerRadius = 8;
        _hover.alphaValue = 0;
        _warning = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _warning.fillColor = [NSColor.systemOrangeColor colorWithAlphaComponent:0.13];
        _warning.cornerRadius = 8;
        _warning.hidden = YES;
        _track = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _track.fillColor = [NSColor.labelColor colorWithAlphaComponent:0.12];
        _track.cornerRadius = 2;
        _fill = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _fill.fillColor = NSColor.controlAccentColor;
        _fill.cornerRadius = 2;
        _icon = [[GustPassthroughImageView alloc] initWithFrame:NSZeroRect];
        _icon.imageScaling = NSImageScaleProportionallyDown;
        _badge = [[GustPassthroughImageView alloc] initWithFrame:NSZeroRect];
        _badge.image = [Symbol(@"exclamationmark.triangle.fill", @"Potentially harmful file", 12, NSFontWeightSemibold)
            imageWithSymbolConfiguration:[NSImageSymbolConfiguration configurationWithPaletteColors:@[NSColor.blackColor, NSColor.systemOrangeColor]]];
        _badge.hidden = YES;
        _name = [NSTextField labelWithString:@""];
        _name.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
        _name.lineBreakMode = NSLineBreakByTruncatingMiddle;
        _detail = [NSTextField labelWithString:@""];
        _detail.font = [NSFont systemFontOfSize:11.5];
        _detail.textColor = NSColor.secondaryLabelColor;
        _detail.lineBreakMode = NSLineBreakByTruncatingTail;
        _primary = [[GustToolButton alloc] initWithFrame:NSMakeRect(0, 0, 28, 28)];
        _primary.symbolSize = 13;
        _primary.target = self;
        _primary.action = @selector(primaryPressed:);
        _secondary = [[GustToolButton alloc] initWithFrame:NSMakeRect(0, 0, 28, 28)];
        _secondary.symbolSize = 13;
        _secondary.target = self;
        _secondary.action = @selector(secondaryPressed:);
        _secondary.hidden = YES;
        for (NSView *view in @[_hover, _warning, _track, _fill, _icon, _badge, _name, _detail, _primary, _secondary]) {
            [self addSubview:view];
        }
    }
    return self;
}
- (BOOL)isFlipped { return YES; }
- (NSView *)hitTest:(NSPoint)point {
    NSView *hit = [super hitTest:point];
    if (hit == _primary || (hit == _secondary && !_secondary.hidden)) return hit;
    return hit ? self : nil;
}
- (void)layout {
    [super layout];
    CGFloat width = self.bounds.size.width;
    _hover.frame = NSInsetRect(self.bounds, 6, 2);
    _warning.frame = NSInsetRect(self.bounds, 6, 2);
    _icon.frame = NSMakeRect(16, 11, 30, 30);
    _badge.frame = NSMakeRect(32, 28, 16, 16);
    CGFloat textX = 56, textWidth = width - textX - 52 - (_secondary.hidden ? 0 : 32);
    BOOL progressVisible = !_track.hidden;
    _name.frame = NSMakeRect(textX, progressVisible ? 8 : 10, textWidth, 17);
    _detail.frame = NSMakeRect(textX, progressVisible ? 40 : 28, textWidth, 15);
    _primary.frame = NSMakeRect(width - 44, 12, 28, 28);
    _secondary.frame = NSMakeRect(width - 76, 12, 28, 28);
    _track.frame = NSMakeRect(textX, 29, textWidth, 4);
    [self layoutFill];
}
- (CGFloat)fraction {
    GustDownloadEntry *item = self.item;
    if (item.bytesTotal <= 0) return 0.0;
    return MAX(0, MIN(1, (double)item.bytesReceived / (double)item.bytesTotal));
}
- (void)layoutFill {
    CGFloat width = _track.frame.size.width;
    BOOL indeterminate = self.item.state == GustDownloadEntryStateInProgress && self.item.bytesTotal <= 0;
    CGFloat fill = indeterminate ? width * 0.3 : width * [self fraction];
    NSRect frame = NSMakeRect(_track.frame.origin.x, _track.frame.origin.y, fill, 4);
    if (self.window && !indeterminate) Animate(0.25, ^{ self->_fill.animator.frame = frame; }, nil);
    else _fill.frame = frame;
}
- (void)configurePrimary:(NSString *)symbol label:(NSString *)label action:(NSString *)action {
    _primaryAction = action;
    _primary.iconColor = NSColor.secondaryLabelColor;
    [_primary setSymbol:symbol label:label animated:YES];
    _primary.toolTip = label;
    _primary.iconView.symbolConfiguration = [NSImageSymbolConfiguration configurationWithPointSize:16 weight:NSFontWeightRegular];
}
- (void)configureSecondary:(NSString *)symbol label:(NSString *)label action:(NSString *)action {
    _secondaryAction = action;
    BOOL show = action != nil;
    BOOL changed = _secondary.hidden == show;
    _secondary.hidden = !show;
    if (show) {
        _secondary.iconColor = NSColor.secondaryLabelColor;
        [_secondary setSymbol:symbol label:label animated:YES];
        _secondary.toolTip = label;
        _secondary.iconView.symbolConfiguration = [NSImageSymbolConfiguration configurationWithPointSize:16 weight:NSFontWeightRegular];
    }
    if (changed) [self setNeedsLayout:YES];
}
- (void)refresh {
    GustDownloadEntry *item = self.item;
    _name.stringValue = EntryDisplayName(item);
    NSString *key = nil;
    NSImage *icon = IconForEntry(item, &key);
    if (![key isEqualToString:_iconKey]) { _icon.image = icon; _iconKey = key; }
    BOOL showsBar = item.state == GustDownloadEntryStateInProgress || item.state == GustDownloadEntryStatePaused;
    _track.hidden = !showsBar;
    _fill.hidden = !showsBar;
    _warning.hidden = !item.dangerous;
    _badge.hidden = !item.dangerous;

    NSString *detail = @"";
    NSString *size = item.bytesTotal > 0
        ? [NSString stringWithFormat:@"%@ of %@", ByteString(item.bytesReceived), ByteString(item.bytesTotal)]
        : [NSString stringWithFormat:@"%@ downloaded", ByteString(item.bytesReceived)];
    switch (item.state) {
        case GustDownloadEntryStateInProgress: {
            NSMutableArray<NSString *> *rest = [NSMutableArray array];
            if (item.bytesPerSecond > 0) [rest addObject:[NSString stringWithFormat:@"%@/s", ByteString((int64_t)item.bytesPerSecond)]];
            NSString *eta = EtaString(item.etaSeconds);
            if (eta) [rest addObject:eta];
            detail = rest.count ? [NSString stringWithFormat:@"%@ — %@", size, [rest componentsJoinedByString:@", "]] : size;
            [self configurePrimary:@"xmark.circle.fill" label:@"Cancel download" action:@"cancel"];
            [self configureSecondary:@"pause.circle.fill" label:@"Pause download" action:@"pause"];
            break;
        }
        case GustDownloadEntryStateQueued:
            detail = @"Waiting to start…";
            [self configurePrimary:@"xmark.circle.fill" label:@"Cancel download" action:@"cancel"];
            [self configureSecondary:nil label:nil action:nil];
            break;
        case GustDownloadEntryStatePaused:
            detail = [NSString stringWithFormat:@"Paused — %@", size];
            [self configurePrimary:@"xmark.circle.fill" label:@"Cancel download" action:@"cancel"];
            [self configureSecondary:@"play.circle.fill" label:@"Resume download" action:@"resume"];
            break;
        case GustDownloadEntryStateCompleted:
            detail = item.dangerous
                ? [NSString stringWithFormat:@"May be harmful — %@", ByteString(item.bytesTotal)]
                : [NSString stringWithFormat:@"Completed — %@", ByteString(item.bytesTotal)];
            [self configurePrimary:@"magnifyingglass.circle.fill" label:@"Show in Finder" action:@"reveal"];
            [self configureSecondary:nil label:nil action:nil];
            break;
        case GustDownloadEntryStateFailed:
            detail = item.errorMessage ?: @"Download failed";
            [self configurePrimary:@"arrow.clockwise.circle.fill" label:@"Retry download" action:@"retry"];
            [self configureSecondary:@"trash.circle.fill" label:@"Remove from list" action:@"remove"];
            break;
        case GustDownloadEntryStateCancelled:
            detail = @"Cancelled";
            [self configurePrimary:@"arrow.clockwise.circle.fill" label:@"Retry download" action:@"retry"];
            [self configureSecondary:@"trash.circle.fill" label:@"Remove from list" action:@"remove"];
            break;
    }
    if (item.dangerous && !EntryIsFinished(item)) detail = [@"May be harmful — " stringByAppendingString:detail];
    _detail.stringValue = detail;
    _detail.textColor = item.state == GustDownloadEntryStateFailed ? NSColor.systemRedColor
        : item.dangerous ? NSColor.systemOrangeColor : NSColor.secondaryLabelColor;
    _detail.toolTip = item.dangerous ? @"This kind of file can run code. Open it only if you trust where it came from." : nil;
    self.toolTip = item.sourceURL.absoluteString;
    [self setAccessibilityLabel:[NSString stringWithFormat:@"%@, %@", _name.stringValue, detail]];
    [self setAccessibilityRole:NSAccessibilityGroupRole];
    [self setAccessibilityIdentifier:[NSString stringWithFormat:@"chrome.download.%@", item.identifier]];
    [self setNeedsLayout:YES];
    [self layoutFill];
}
- (void)primaryPressed:(id)sender { (void)sender; [self.owner downloadRow:self perform:_primaryAction]; }
- (void)secondaryPressed:(id)sender { (void)sender; if (_secondaryAction) [self.owner downloadRow:self perform:_secondaryAction]; }
- (void)mouseDown:(NSEvent *)event {
    if (event.clickCount >= 2 && self.item.state == GustDownloadEntryStateCompleted) {
        [self.owner downloadRow:self perform:@"open"];
    }
}
- (void)mouseUp:(NSEvent *)event {
    if (event.clickCount == 1 && self.item.state == GustDownloadEntryStateCompleted) {
        [self.owner downloadRow:self perform:@"open"];
    }
}
- (NSMenu *)menuForEvent:(NSEvent *)event {
    (void)event;
    NSMenu *menu = [[NSMenu alloc] init];
    GustDownloadEntryState state = self.item.state;
    if (state == GustDownloadEntryStateCompleted) {
        [menu addItemWithTitle:@"Open" action:@selector(menuOpen:) keyEquivalent:@""].target = self;
        [menu addItemWithTitle:@"Show in Finder" action:@selector(menuReveal:) keyEquivalent:@""].target = self;
    }
    if (state == GustDownloadEntryStateInProgress) [menu addItemWithTitle:@"Pause" action:@selector(menuPause:) keyEquivalent:@""].target = self;
    if (state == GustDownloadEntryStatePaused) [menu addItemWithTitle:@"Resume" action:@selector(menuResume:) keyEquivalent:@""].target = self;
    if (EntryIsActive(self.item) || state == GustDownloadEntryStatePaused) {
        [menu addItemWithTitle:@"Cancel" action:@selector(menuCancel:) keyEquivalent:@""].target = self;
    }
    if (state == GustDownloadEntryStateFailed || state == GustDownloadEntryStateCancelled) {
        [menu addItemWithTitle:@"Retry" action:@selector(menuRetry:) keyEquivalent:@""].target = self;
    }
    if (self.item.sourceURL) [menu addItemWithTitle:@"Copy Download Link" action:@selector(menuCopy:) keyEquivalent:@""].target = self;
    [menu addItemWithTitle:@"Remove From List" action:@selector(menuRemove:) keyEquivalent:@""].target = self;
    return menu;
}
- (void)menuOpen:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"open"]; }
- (void)menuReveal:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"reveal"]; }
- (void)menuPause:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"pause"]; }
- (void)menuResume:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"resume"]; }
- (void)menuCancel:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"cancel"]; }
- (void)menuRetry:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"retry"]; }
- (void)menuCopy:(id)sender {
    (void)sender;
    [NSPasteboard.generalPasteboard clearContents];
    [NSPasteboard.generalPasteboard setString:self.item.sourceURL.absoluteString forType:NSPasteboardTypeString];
}
- (void)menuRemove:(id)sender { (void)sender; [self.owner downloadRow:self perform:@"remove"]; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking) [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)mouseEntered:(NSEvent *)event { (void)event; SetAlpha(_hover, 1, YES); }
- (void)mouseExited:(NSEvent *)event { (void)event; SetAlpha(_hover, 0, YES); }
@end

static const CGFloat kDownloadRowHeight = 56;
static const CGFloat kDownloadPanelWidth = 380;
static const CGFloat kDownloadHeaderHeight = 44;

static void DispatchDownloadAction(GustDownloadsController *controller, GustDownloadEntry *item, NSString *action) {
    id<GustDownloadsControllerDelegate> delegate = controller.delegate;
    static NSDictionary<NSString *, NSString *> *selectors;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        selectors = @{
            @"cancel": @"downloadsController:didRequestCancel:",
            @"retry": @"downloadsController:didRequestRetry:",
            @"open": @"downloadsController:didRequestOpen:",
            @"reveal": @"downloadsController:didRequestReveal:",
            @"pause": @"downloadsController:didRequestPause:",
            @"resume": @"downloadsController:didRequestResume:",
            @"remove": @"downloadsController:didRequestRemove:",
        };
    });
    SEL selector = selectors[action] ? NSSelectorFromString(selectors[action]) : NULL;
    if (selector && [delegate respondsToSelector:selector]) {
        IMP implementation = [(NSObject *)delegate methodForSelector:selector];
        ((void (*)(id, SEL, id, id))implementation)(delegate, selector, controller, item);
        return;
    }
    // No backend attached: do what can be done locally.
    if ([action isEqualToString:@"remove"]) { [controller removeDownload:item.identifier]; return; }
    if (item.state == GustDownloadEntryStateCompleted && item.fileURL) {
        if ([action isEqualToString:@"open"]) [NSWorkspace.sharedWorkspace openURL:item.fileURL];
        else if ([action isEqualToString:@"reveal"]) [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[item.fileURL]];
    }
}

// The popover is its own window, and it is key while open. Cmd-J has to work from here too,
// otherwise it would only open the popover and never close it.
@interface GustDownloadsRootView : NSView
@property(nonatomic, copy) void (^onToggle)(void);
@end
@implementation GustDownloadsRootView
- (BOOL)performKeyEquivalent:(NSEvent *)event {
    NSEventModifierFlags mask = NSEventModifierFlagCommand | NSEventModifierFlagShift |
                                NSEventModifierFlagControl | NSEventModifierFlagOption;
    if (event.type == NSEventTypeKeyDown && (event.modifierFlags & mask) == NSEventModifierFlagCommand &&
        [event.charactersIgnoringModifiers.lowercaseString isEqualToString:@"j"] && self.onToggle) {
        self.onToggle();
        return YES;
    }
    return [super performKeyEquivalent:event];
}
@end

@interface GustDownloadsPanel : NSViewController <GustDownloadRowDelegate>
@property(nonatomic, copy) void (^onToggle)(void);
@property(nonatomic, weak) GustDownloadsController *controller;
- (void)reload;
- (CGFloat)preferredHeight;
@end
@implementation GustDownloadsPanel {
    NSTextField *_title;
    GustToolButton *_clear;
    NSView *_separator;
    NSScrollView *_scroll;
    NSView *_list;
    NSTextField *_empty;
    NSMutableArray<GustDownloadRow *> *_rows;
    BOOL _scrolledToTop;
}
- (void)loadView {
    GustDownloadsRootView *root = [[GustDownloadsRootView alloc] initWithFrame:NSMakeRect(0, 0, kDownloadPanelWidth, 200)];
    root.onToggle = self.onToggle;
    _rows = [NSMutableArray array];
    _title = [NSTextField labelWithString:@"Downloads"];
    _title.font = [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold];
    _clear = [[GustToolButton alloc] initWithFrame:NSMakeRect(0, 0, 28, 28)];
    _clear.symbolSize = 13;
    [_clear setSymbol:@"trash" label:@"Clear finished downloads" animated:NO];
    _clear.toolTip = @"Clear finished downloads";
    [_clear setAccessibilityIdentifier:@"chrome.downloads.clear"];
    _clear.target = self;
    _clear.action = @selector(clearPressed:);
    _separator = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
    ((GustSurfaceView *)_separator).fillColor = HairlineColor();
    _list = [[NSView alloc] initWithFrame:NSZeroRect];
    _scroll = [[NSScrollView alloc] initWithFrame:NSZeroRect];
    _scroll.drawsBackground = NO;
    _scroll.hasVerticalScroller = YES;
    _scroll.autohidesScrollers = YES;
    _scroll.scrollerStyle = NSScrollerStyleOverlay;
    _scroll.documentView = _list;
    _empty = [NSTextField labelWithString:@"No downloads in this session"];
    _empty.alignment = NSTextAlignmentCenter;
    _empty.textColor = NSColor.secondaryLabelColor;
    _empty.font = [NSFont systemFontOfSize:12.5];
    for (NSView *view in @[_title, _clear, _separator, _scroll, _empty]) [root addSubview:view];
    self.view = root;
    [self reload];
}
- (void)clearPressed:(id)sender {
    (void)sender;
    GustDownloadsController *controller = self.controller;
    id<GustDownloadsControllerDelegate> delegate = controller.delegate;
    if ([delegate respondsToSelector:@selector(downloadsControllerDidRequestClearFinished:)]) {
        [delegate downloadsControllerDidRequestClearFinished:controller];
    } else {
        [controller clearFinished];
    }
}
- (CGFloat)preferredHeight {
    NSUInteger count = self.controller.items.count;
    if (!count) return kDownloadHeaderHeight + 84;
    return kDownloadHeaderHeight + MIN(6, count) * kDownloadRowHeight + 8;
}
- (void)reload {
    if (!self.isViewLoaded) return;
    NSArray<GustDownloadEntry *> *items = self.controller.items;
    NSMutableArray<GustDownloadRow *> *ordered = [NSMutableArray array];
    for (GustDownloadEntry *item in items) {
        GustDownloadRow *row = nil;
        for (GustDownloadRow *existing in _rows) if (existing.item == item) { row = existing; break; }
        if (!row) {
            row = [[GustDownloadRow alloc] initWithFrame:NSMakeRect(0, 0, kDownloadPanelWidth, kDownloadRowHeight)];
            row.item = item;
            row.owner = self;
            [_list addSubview:row];
        }
        [row refresh];
        [ordered addObject:row];
    }
    for (GustDownloadRow *row in _rows) if (![ordered containsObject:row]) [row removeFromSuperview];
    if (ordered.count != _rows.count) _scrolledToTop = NO;
    _rows = ordered;
    _empty.hidden = items.count > 0;
    _scroll.hidden = items.count == 0;
    _clear.enabled = [items indexOfObjectPassingTest:^BOOL(GustDownloadEntry *item, NSUInteger i, BOOL *stop) {
        (void)i; (void)stop;
        return EntryIsFinished(item);
    }] != NSNotFound;
    [self.view setNeedsLayout:YES];
    NSSize size = NSMakeSize(kDownloadPanelWidth, [self preferredHeight]);
    self.preferredContentSize = size;
}
- (void)viewDidLayout {
    [super viewDidLayout];
    NSRect bounds = self.view.bounds;
    CGFloat top = bounds.size.height;
    _title.frame = NSMakeRect(16, top - 32, 220, 20);
    _clear.frame = NSMakeRect(bounds.size.width - 44, top - 36, 28, 28);
    _separator.frame = NSMakeRect(0, top - kDownloadHeaderHeight, bounds.size.width, 1);
    _scroll.frame = NSMakeRect(0, 0, bounds.size.width, top - kDownloadHeaderHeight);
    _empty.frame = NSMakeRect(16, (top - kDownloadHeaderHeight) / 2 - 8, bounds.size.width - 32, 18);
    // Newest first, from the top: the list view is not flipped, so lay rows out downward from its top.
    CGFloat height = MAX(_rows.count * kDownloadRowHeight + 8, _scroll.bounds.size.height);
    _list.frame = NSMakeRect(0, 0, bounds.size.width, height);
    CGFloat y = height - 4;
    for (GustDownloadRow *row in _rows) {
        y -= kDownloadRowHeight;
        row.frame = NSMakeRect(0, y, bounds.size.width, kDownloadRowHeight);
    }
    if (!_scrolledToTop) {
        _scrolledToTop = YES;
        [_list scrollPoint:NSMakePoint(0, height)];
    }
}
- (void)downloadRow:(GustDownloadRow *)row perform:(NSString *)action {
    DispatchDownloadAction(self.controller, row.item, action);
}
@end

#pragma mark - Download toast

// A short-lived card at the lower right of the window: "Download complete" with the file's
// icon and a button that shows it in Finder. It never takes keyboard focus.
@interface GustDownloadToast : NSVisualEffectView
@property(nonatomic, copy) void (^onReveal)(void);
@property(nonatomic, copy) void (^onActivate)(void);
@property(nonatomic) NSUInteger generation;
- (void)configureForEntry:(GustDownloadEntry *)entry;
@end
@implementation GustDownloadToast {
    NSImageView *_icon;
    NSTextField *_title;
    NSTextField *_subtitle;
    GustToolButton *_reveal;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.material = NSVisualEffectMaterialPopover;
        self.blendingMode = NSVisualEffectBlendingModeWithinWindow;
        self.state = NSVisualEffectStateActive;
        self.wantsLayer = YES;
        self.layer.cornerRadius = 12;
        self.layer.cornerCurve = kCACornerCurveContinuous;
        self.layer.borderWidth = 0.5;
        self.layer.borderColor = NSColor.separatorColor.CGColor;
        _icon = [[GustPassthroughImageView alloc] initWithFrame:NSMakeRect(12, 11, 30, 30)];
        _icon.imageScaling = NSImageScaleProportionallyDown;
        _title = [NSTextField labelWithString:@""];
        _title.font = [NSFont systemFontOfSize:12 weight:NSFontWeightSemibold];
        _subtitle = [NSTextField labelWithString:@""];
        _subtitle.font = [NSFont systemFontOfSize:12];
        _subtitle.textColor = NSColor.secondaryLabelColor;
        _subtitle.lineBreakMode = NSLineBreakByTruncatingMiddle;
        _reveal = [[GustToolButton alloc] initWithFrame:NSMakeRect(0, 0, 28, 28)];
        _reveal.symbolSize = 14;
        [_reveal setSymbol:@"magnifyingglass.circle.fill" label:@"Show in Finder" animated:NO];
        _reveal.toolTip = @"Show in Finder";
        _reveal.iconColor = NSColor.secondaryLabelColor;
        _reveal.target = self;
        _reveal.action = @selector(revealPressed:);
        [_reveal setAccessibilityIdentifier:@"chrome.download-toast.reveal"];
        for (NSView *view in @[_icon, _title, _subtitle, _reveal]) [self addSubview:view];
        [self setAccessibilityIdentifier:@"chrome.download-toast"];
    }
    return self;
}
- (void)layout {
    [super layout];
    CGFloat width = self.bounds.size.width;
    _icon.frame = NSMakeRect(12, 11, 30, 30);
    _title.frame = NSMakeRect(52, 27, width - 52 - 48, 16);
    _subtitle.frame = NSMakeRect(52, 9, width - 52 - 48, 16);
    _reveal.frame = NSMakeRect(width - 40, 12, 28, 28);
}
- (void)configureForEntry:(GustDownloadEntry *)entry {
    BOOL failed = entry.state == GustDownloadEntryStateFailed;
    NSString *title = failed ? @"Download failed"
        : entry.dangerous ? @"Download complete — may be harmful" : @"Download complete";
    _title.stringValue = title;
    _title.textColor = failed ? NSColor.systemRedColor : entry.dangerous ? NSColor.systemOrangeColor : NSColor.labelColor;
    _subtitle.stringValue = failed && entry.errorMessage.length
        ? [NSString stringWithFormat:@"%@ — %@", EntryDisplayName(entry), entry.errorMessage]
        : EntryDisplayName(entry);
    _icon.image = failed ? Symbol(@"exclamationmark.triangle.fill", @"Download failed", 22, NSFontWeightRegular)
                         : IconForEntry(entry, NULL);
    _icon.contentTintColor = failed ? NSColor.systemRedColor : nil;
    _reveal.hidden = failed;
    [self setAccessibilityLabel:[NSString stringWithFormat:@"%@, %@", title, EntryDisplayName(entry)]];
    [self setNeedsLayout:YES];
}
- (void)revealPressed:(id)sender { (void)sender; if (self.onReveal) self.onReveal(); }
- (void)mouseUp:(NSEvent *)event {
    (void)event;
    if (self.onActivate) self.onActivate();
}
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }
@end

#pragma mark - Tabs

@class GustTabView;
@protocol GustTabOwner <NSObject>
- (void)tab:(GustTabView *)tab mouseDown:(NSEvent *)event;
- (void)tab:(GustTabView *)tab mouseDragged:(NSEvent *)event;
- (void)tab:(GustTabView *)tab mouseUp:(NSEvent *)event;
- (void)tabRequestsClose:(GustTabView *)tab viaButton:(BOOL)button;
- (NSMenu *)menuForTab:(GustTabView *)tab;
@end

@interface GustTabView : NSView
@property(nonatomic, strong) GustChromeTabItem *item;
@property(nonatomic, weak) id<GustTabOwner> owner;
@property(nonatomic) BOOL selected;
@property(nonatomic) BOOL isNew;
@property(nonatomic) BOOL closing;
@property(nonatomic) NSUInteger index;
- (void)setSelected:(BOOL)selected animated:(BOOL)animated;
- (void)setDragging:(BOOL)dragging;
- (void)refresh;
@end

static NSString *DisplayTitle(GustChromeTabItem *item, BOOL *placeholder) {
    NSString *title = item.title;
    BOOL real = title.length && !(item.loading && [title isEqualToString:@"Loading…"]);
    if (placeholder) *placeholder = !real;
    if (real) return title;
    if (item.URLString.length) return HostOfURL(item.URLString);
    return @"New Tab";
}

@implementation GustTabView {
    GustSurfaceView *_fill;
    GustSurfaceView *_hover;
    NSImageView *_icon;
    GustSpinnerView *_spinner;
    NSTextField *_title;
    GustToolButton *_close;
    NSTrackingArea *_tracking;
    BOOL _hovered;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        self.layer.cornerRadius = 8;
        self.layer.cornerCurve = kCACornerCurveContinuous;
        self.layer.masksToBounds = YES;
        _fill = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _fill.fillColor = ToolbarColor();
        _fill.cornerRadius = 8;
        _fill.alphaValue = 0;
        _hover = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _hover.fillColor = TabHoverColor();
        _hover.cornerRadius = 8;
        _hover.alphaValue = 0;
        _icon = [[GustPassthroughImageView alloc] initWithFrame:NSMakeRect(0, 0, 16, 16)];
        _icon.imageScaling = NSImageScaleProportionallyDown;
        _spinner = [[GustSpinnerView alloc] initWithFrame:NSMakeRect(0, 0, 16, 16)];
        _spinner.hidden = YES;
        _title = [NSTextField labelWithString:@""];
        _title.font = [NSFont systemFontOfSize:12];
        _title.lineBreakMode = NSLineBreakByTruncatingTail;
        _title.cell.usesSingleLineMode = YES;
        [_title setAccessibilityElement:NO];
        _close = [[GustToolButton alloc] initWithFrame:NSMakeRect(0, 0, 20, 20)];
        _close.symbolSize = 9;
        _close.cornerRadius = 5;
        _close.iconColor = NSColor.secondaryLabelColor;
        [_close setSymbol:@"xmark" label:@"Close tab" animated:NO];
        _close.iconView.symbolConfiguration = [NSImageSymbolConfiguration configurationWithPointSize:9 weight:NSFontWeightSemibold];
        _close.target = self;
        _close.action = @selector(closePressed:);
        _close.alphaValue = 0;
        for (NSView *view in @[_fill, _hover, _icon, _spinner, _title, _close]) [self addSubview:view];
    }
    return self;
}
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }
- (BOOL)mouseDownCanMoveWindow { return NO; }
- (BOOL)isOpaque { return NO; }
- (void)layout {
    [super layout];
    NSRect bounds = self.bounds;
    _fill.frame = bounds;
    _hover.frame = bounds;
    CGFloat height = bounds.size.height;
    _icon.frame = NSMakeRect(10, (height - 16) / 2, 16, 16);
    _spinner.frame = _icon.frame;
    _close.frame = NSMakeRect(bounds.size.width - 26, (height - 20) / 2, 20, 20);
    CGFloat titleHeight = 16;
    // Narrow background tabs give the title the close button's space until hovered.
    BOOL reserveClose = _selected || _hovered || bounds.size.width >= 150;
    _title.frame = NSMakeRect(34, (height - titleHeight) / 2,
                              MAX(0, bounds.size.width - 34 - (reserveClose ? 30 : 12)), titleHeight);
}
- (NSView *)hitTest:(NSPoint)point {
    NSView *hit = [super hitTest:point];
    if (!hit) return nil;
    if (hit == _close && _close.alphaValue > 0.3) return _close;
    return self;
}
- (void)setSelected:(BOOL)selected { [self setSelected:selected animated:NO]; }
- (void)setSelected:(BOOL)selected animated:(BOOL)animated {
    _selected = selected;
    [self updateAppearanceAnimated:animated];
}
- (void)updateAppearanceAnimated:(BOOL)animated {
    SetAlpha(_fill, _selected ? 1 : 0, animated);
    SetAlpha(_hover, (!_selected && _hovered) ? 1 : 0, animated);
    SetAlpha(_close, (_selected || _hovered) ? 1 : 0, animated);
    _title.textColor = _selected ? NSColor.labelColor : NSColor.secondaryLabelColor;
    [self setNeedsLayout:YES];
}
- (void)setDragging:(BOOL)dragging {
    _fill.fillColor = dragging ? Dyn(White(1, 1), White(0.22, 1)) : ToolbarColor();
    if (dragging) SetAlpha(_fill, 1, NO);
}
- (void)refresh {
    BOOL placeholder = NO;
    NSString *title = DisplayTitle(self.item, &placeholder);
    _title.stringValue = title;
    if (self.item.loading) {
        _icon.hidden = YES;
        _spinner.hidden = NO;
        _spinner.spinning = YES;
    } else {
        _spinner.hidden = YES;
        _spinner.spinning = NO;
        _icon.hidden = NO;
        if (self.item.failed) {
            _icon.image = [Symbol(@"exclamationmark.triangle.fill", @"Load failed", 12, NSFontWeightMedium)
                imageWithSymbolConfiguration:[NSImageSymbolConfiguration configurationWithPaletteColors:@[NSColor.systemOrangeColor]]];
        } else if (!self.item.URLString.length) {
            _icon.image = Symbol(@"globe", @"New tab", 13, NSFontWeightRegular);
        } else {
            _icon.image = Monogram(HostOfURL(self.item.URLString));
        }
    }
    _icon.contentTintColor = self.item.failed ? nil : NSColor.secondaryLabelColor;
    self.toolTip = self.item.URLString.length ? [NSString stringWithFormat:@"%@\n%@", title, self.item.URLString] : title;
    [_close setAccessibilityLabel:[NSString stringWithFormat:@"Close tab, %@", title]];
    _close.toolTip = @"Close tab";
    [self setAccessibilityIdentifier:[NSString stringWithFormat:@"chrome.tab.%lu", (unsigned long)self.index]];
    [_close setAccessibilityIdentifier:[NSString stringWithFormat:@"chrome.tab.%lu.close", (unsigned long)self.index]];
    [self updateAppearanceAnimated:NO];
}
- (void)closePressed:(id)sender { (void)sender; [self.owner tabRequestsClose:self viaButton:YES]; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking) [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveInActiveApp | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)mouseEntered:(NSEvent *)event { (void)event; _hovered = YES; [self updateAppearanceAnimated:YES]; [self setNeedsLayout:YES]; }
- (void)mouseExited:(NSEvent *)event { (void)event; _hovered = NO; [self updateAppearanceAnimated:YES]; [self setNeedsLayout:YES]; }
- (void)mouseDown:(NSEvent *)event { [self.owner tab:self mouseDown:event]; }
- (void)mouseDragged:(NSEvent *)event { [self.owner tab:self mouseDragged:event]; }
- (void)mouseUp:(NSEvent *)event { [self.owner tab:self mouseUp:event]; }
- (void)otherMouseUp:(NSEvent *)event {
    if (event.buttonNumber == 2 && NSPointInRect([self convertPoint:event.locationInWindow fromView:nil], self.bounds)) {
        [self.owner tabRequestsClose:self viaButton:NO];
    }
}
- (NSMenu *)menuForEvent:(NSEvent *)event { (void)event; return [self.owner menuForTab:self]; }

- (BOOL)isAccessibilityElement { return YES; }
- (NSAccessibilityRole)accessibilityRole { return NSAccessibilityRadioButtonRole; }
- (NSString *)accessibilityLabel { return _title.stringValue; }
- (id)accessibilityValue { return @(self.selected ? 1 : 0); }
- (BOOL)accessibilityPerformPress {
    NSEvent *none = nil;
    [self.owner tab:self mouseDown:none];
    [self.owner tab:self mouseUp:none];
    return YES;
}
- (NSArray *)accessibilityCustomActions {
    __weak GustTabView *weakSelf = self;
    return @[[[NSAccessibilityCustomAction alloc] initWithName:@"Close Tab" handler:^BOOL{
        [weakSelf.owner tabRequestsClose:weakSelf viaButton:NO];
        return YES;
    }]];
}
@end

@protocol GustTabClipOwner <NSObject>
- (void)tabClipScrolled:(NSEvent *)event;
- (void)tabClipMouseExited;
@end

@interface GustTabClipView : NSView
@property(nonatomic, weak) id<GustTabClipOwner> owner;
@end
@implementation GustTabClipView {
    NSTrackingArea *_tracking;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        self.layer.masksToBounds = YES;
        [self setAccessibilityRole:NSAccessibilityTabGroupRole];
        [self setAccessibilityLabel:@"Tabs"];
    }
    return self;
}
- (BOOL)isFlipped { return YES; }
- (void)scrollWheel:(NSEvent *)event { [self.owner tabClipScrolled:event]; }
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (_tracking) [self removeTrackingArea:_tracking];
    _tracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveInActiveApp | NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [self addTrackingArea:_tracking];
}
- (void)mouseExited:(NSEvent *)event { (void)event; [self.owner tabClipMouseExited]; }
- (NSArray *)accessibilitySelectedChildren {
    NSMutableArray *selected = [NSMutableArray array];
    for (GustTabView *tab in self.subviews) if ([tab isKindOfClass:GustTabView.class] && tab.selected) [selected addObject:tab];
    return selected;
}
@end

#pragma mark - Chrome

@implementation GustChromeTabItem
- (instancetype)init {
    if ((self = [super init])) { _title = @""; _URLString = @""; }
    return self;
}
@end

@interface GustChromeView () <GustTabOwner, GustTabClipOwner, NSTextFieldDelegate, NSPopoverDelegate>
@end

@implementation GustChromeView {
    GustSurfaceView *_stripBackground;
    GustSurfaceView *_toolbarBackground;
    GustSurfaceView *_hairline;
    GustTabClipView *_tabClip;
    NSMutableArray<GustTabView *> *_tabViews;
    GustToolButton *_back, *_forward, *_reload, *_menu, *_newTab, *_listTabs, *_star;
    GustDownloadsButton *_downloadsButton;
    GustDownloadsController *_downloads;
    NSPopover *_downloadsPopover;
    GustDownloadsPanel *_downloadsPanel;
    GustDownloadToast *_toast;
    NSUInteger _toastGeneration;
    BOOL _downloadsButtonForced;  // Shown only so a keyboard shortcut has something to anchor on
    GustPillField *_pill;
    GustPassthroughImageView *_statusIcon;
    GustProgressView *_progress;
    GustAddressStatus _status;
    BOOL _bookmarked;
    BOOL _loading;
    NSUInteger _activeIndex;
    CGFloat _scrollOffset;
    CGFloat _tabWidth;
    CGFloat _contentWidth;
    CGFloat _clipWidth;
    CGFloat _frozenTabWidth;
    BOOL _overflow;
    BOOL _revealActive;
    CAGradientLayer *_fadeMask;
    // Drag state
    GustTabView *_dragTab;
    BOOL _dragActive;
    NSPoint _dragStart;
    CGFloat _dragGrab;
    NSUInteger _dragFrom;
    NSUInteger _dragCurrent;
    NSArray<GustChromeTabItem *> *_deferredItems;
    NSUInteger _deferredActive;
    NSArray<GustTabView *> *_closingViews;
}

- (BOOL)isFlipped { return YES; }
- (BOOL)mouseDownCanMoveWindow { return NO; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { (void)event; return YES; }

- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        self.wantsLayer = YES;
        _tabViews = [NSMutableArray array];
        _closingViews = @[];
        _stripBackground = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _stripBackground.fillColor = StripColor();
        _toolbarBackground = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _toolbarBackground.fillColor = ToolbarColor();
        _hairline = [[GustSurfaceView alloc] initWithFrame:NSZeroRect];
        _hairline.fillColor = HairlineColor();
        [self addSubview:_stripBackground];
        [self addSubview:_toolbarBackground];
        [self addSubview:_hairline];

        _tabClip = [[GustTabClipView alloc] initWithFrame:NSZeroRect];
        _tabClip.owner = self;
        [self addSubview:_tabClip];
        _newTab = MakeToolButton(@"plus", @"New tab", @"chrome.new-tab", 13);
        _newTab.toolTip = @"New tab (⌘T)";
        _newTab.cornerRadius = 8;
        _listTabs = MakeToolButton(@"chevron.down", @"List all tabs", @"chrome.list-tabs", 11);
        _listTabs.target = self;
        _listTabs.action = @selector(showAllTabs:);
        _listTabs.hidden = YES;
        [self addSubview:_newTab];
        [self addSubview:_listTabs];

        _back = MakeToolButton(@"chevron.left", @"Back", @"chrome.back", 14);
        _back.toolTip = @"Back (⌘[)";
        _forward = MakeToolButton(@"chevron.right", @"Forward", @"chrome.forward", 14);
        _forward.toolTip = @"Forward (⌘])";
        _reload = MakeToolButton(@"arrow.clockwise", @"Reload", @"chrome.reload", 14);
        _reload.toolTip = @"Reload (⌘R)";
        _menu = MakeToolButton(@"line.3.horizontal", @"Menu", @"chrome.menu", 15);
        _downloadsButton = [[GustDownloadsButton alloc] initWithFrame:NSMakeRect(0, 0, kButtonSize, kButtonSize)];
        _downloadsButton.symbolSize = 14;
        [_downloadsButton setSymbol:@"arrow.down" label:@"Downloads" animated:NO];
        _downloadsButton.toolTip = @"Downloads";
        [_downloadsButton setAccessibilityIdentifier:@"chrome.downloads"];
        _downloadsButton.target = self;
        _downloadsButton.action = @selector(downloadsButtonPressed:);
        _downloadsButton.hidden = YES;
        for (NSView *view in @[_back, _forward, _reload, _menu, _downloadsButton]) [self addSubview:view];

        _pill = [[GustPillField alloc] initWithFrame:NSZeroRect];
        _pill.placeholder = @"Search or enter address";
        GustTextField *field = _pill.textField;
        field.dimsURLPath = YES;
        field.delegate = self;
        [field setAccessibilityLabel:@"Address and search"];
        [field setAccessibilityIdentifier:@"chrome.address"];
        [self addSubview:_pill];
        _progress = [[GustProgressView alloc] initWithFrame:NSZeroRect];
        [_pill addSubview:_progress positioned:NSWindowBelow relativeTo:field];
        _statusIcon = [[GustPassthroughImageView alloc] initWithFrame:NSMakeRect(0, 0, 16, 16)];
        _statusIcon.imageScaling = NSImageScaleNone;
        _statusIcon.wantsLayer = YES;
        [_pill addSubview:_statusIcon];
        _star = MakeToolButton(@"star", @"Bookmark", @"chrome.bookmark", 13);
        _star.toolTip = @"Bookmark this page (⌘D)";
        _star.cornerRadius = 14;
        _star.frame = NSMakeRect(0, 0, 28, 28);
        [_pill addSubview:_star];
        _status = GustAddressStatusEmpty;
        [self updateStatusIconAnimated:NO];

        _downloads = [[GustDownloadsController alloc] init];
        __weak GustChromeView *weakSelf = self;
        _downloads.changeHandler = ^(GustDownloadEntry *entry, GustDownloadsChange change) {
            [weakSelf downloadsDidChange:entry change:change];
        };

        [self setAccessibilityRole:NSAccessibilityToolbarRole];
        [self setAccessibilityLabel:@"Browser toolbar"];
    }
    return self;
}

#pragma mark Properties

- (GustTextField *)addressField { return _pill.textField; }
- (NSButton *)backButton { return _back; }
- (NSButton *)forwardButton { return _forward; }
- (NSButton *)reloadButton { return _reload; }
- (NSButton *)bookmarkButton { return _star; }
- (NSButton *)menuButton { return _menu; }
- (NSButton *)newTabButton { return _newTab; }
- (NSButton *)downloadsButton { return _downloadsButton; }
- (GustDownloadsController *)downloads { return _downloads; }
- (GustAddressStatus)addressStatus { return _status; }
- (BOOL)bookmarked { return _bookmarked; }
- (BOOL)loading { return _loading; }

- (void)setAddressStatus:(GustAddressStatus)status {
    if (_status == status) return;
    _status = status;
    [self updateStatusIconAnimated:YES];
}
- (void)updateStatusIconAnimated:(BOOL)animated {
    NSString *name = @"magnifyingglass", *label = @"Search";
    NSColor *tint = NSColor.secondaryLabelColor;
    switch (_status) {
        case GustAddressStatusEmpty: break;
        case GustAddressStatusLoading: name = @"globe"; label = @"Loading"; break;
        case GustAddressStatusSecure: name = @"lock.fill"; label = @"Secure connection"; break;
        case GustAddressStatusFailed:
            name = @"exclamationmark.triangle.fill"; label = @"Connection failed"; tint = NSColor.systemOrangeColor; break;
    }
    if (animated && !ReduceMotion() && self.window) {
        CATransition *fade = [CATransition animation];
        fade.type = kCATransitionFade;
        fade.duration = 0.18;
        [_statusIcon.layer addAnimation:fade forKey:@"swap"];
    }
    _statusIcon.image = Symbol(name, label, 11.5, NSFontWeightMedium);
    _statusIcon.contentTintColor = tint;
    [_statusIcon setAccessibilityLabel:label];
}
- (void)setBookmarked:(BOOL)bookmarked {
    if (_bookmarked == bookmarked) return;
    _bookmarked = bookmarked;
    NSString *label = bookmarked ? @"Remove bookmark" : @"Bookmark";
    [_star setSymbol:bookmarked ? @"star.fill" : @"star" label:label animated:YES];
    _star.iconColor = bookmarked ? NSColor.controlAccentColor : nil;
    _star.toolTip = bookmarked ? @"Remove bookmark (⌘D)" : @"Bookmark this page (⌘D)";
    if (self.window) [_star bounce];
}
- (void)setLoading:(BOOL)loading {
    if (_loading == loading) return;
    _loading = loading;
    [_reload setSymbol:loading ? @"xmark" : @"arrow.clockwise" label:loading ? @"Stop loading" : @"Reload" animated:YES];
    _reload.toolTip = loading ? @"Stop loading (⌘.)" : @"Reload (⌘R)";
    if (loading) [_progress start];
    else [_progress finish];
}

#pragma mark Appearance

- (void)viewDidChangeBackingProperties {
    [super viewDidChangeBackingProperties];
    [self setNeedsLayout:YES];
}

- (void)viewDidMoveToWindow {
    [super viewDidMoveToWindow];
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center removeObserver:self];
    if (!self.window) return;
    for (NSNotificationName name in @[NSWindowWillEnterFullScreenNotification, NSWindowWillExitFullScreenNotification,
                                      NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification,
                                      NSWindowDidResizeNotification]) {
        [center addObserver:self selector:@selector(windowGeometryChanged:) name:name object:self.window];
    }
    [self setNeedsLayout:YES];
}
- (void)windowGeometryChanged:(NSNotification *)note { (void)note; [self setNeedsLayout:YES]; }
- (void)dealloc { [NSNotificationCenter.defaultCenter removeObserver:self]; }

#pragma mark Layout

- (CGFloat)leadingInset {
    NSWindow *window = self.window;
    if (window.styleMask & NSWindowStyleMaskFullScreen) return 12;
    NSButton *zoom = [window standardWindowButton:NSWindowZoomButton];
    if (zoom.superview && !zoom.hidden) {
        NSRect frame = [self convertRect:zoom.frame fromView:zoom.superview];
        if (frame.size.width > 0 && NSMaxX(frame) > 20 && NSMaxX(frame) < 200) return ceil(NSMaxX(frame)) + 14;
    }
    return 78;
}

- (void)layout {
    [super layout];
    CGFloat width = self.bounds.size.width;
    CGFloat scale = self.window.backingScaleFactor ?: 2;
    _stripBackground.frame = NSMakeRect(0, 0, width, kStripHeight);
    _toolbarBackground.frame = NSMakeRect(0, kStripHeight, width, kToolbarHeight);
    _hairline.frame = NSMakeRect(0, kStripHeight + kToolbarHeight - 1.0 / scale, width, 1.0 / scale);

    CGFloat y = kStripHeight + (kToolbarHeight - kButtonSize) / 2;
    _back.frame = NSMakeRect(10, y, kButtonSize, kButtonSize);
    _forward.frame = NSMakeRect(44, y, kButtonSize, kButtonSize);
    _reload.frame = NSMakeRect(78, y, kButtonSize, kButtonSize);
    CGFloat right = width - 10;
    _menu.frame = NSMakeRect(right - kButtonSize, y, kButtonSize, kButtonSize);
    right -= kButtonSize + 4;
    if (!_downloadsButton.hidden) {
        _downloadsButton.frame = NSMakeRect(right - kButtonSize, y, kButtonSize, kButtonSize);
        right -= kButtonSize + 4;
    }
    CGFloat pillX = 118;
    _pill.frame = NSMakeRect(pillX, kStripHeight + (kToolbarHeight - kPillHeight) / 2,
                             MAX(60, right - 4 - pillX), kPillHeight);
    CGFloat pillWidth = _pill.bounds.size.width;
    BOOL showStar = pillWidth > 150;
    _star.hidden = !showStar;
    _pill.leftInset = 34;
    _pill.rightInset = showStar ? 36 : 12;
    _statusIcon.frame = NSMakeRect(12, (kPillHeight - 16) / 2, 16, 16);
    _star.frame = NSMakeRect(pillWidth - 32, 2, 28, 28);
    _progress.frame = _pill.bounds;

    [self layoutTabsAnimated:NO];
}

- (void)layoutTabsAnimated:(BOOL)animated {
    CGFloat width = self.bounds.size.width;
    CGFloat leading = [self leadingInset];
    NSUInteger count = _tabViews.count;
    CGFloat plusWidth = kButtonSize;
    CGFloat available = MAX(0, width - leading - kStripTrailing);
    CGFloat roomNoOverflow = available - plusWidth - 4;
    CGFloat gaps = count > 1 ? kTabGap * (count - 1) : 0;
    CGFloat minContent = count * kTabMinWidth + gaps;
    _overflow = count > 0 && minContent > roomNoOverflow;
    CGFloat tabWidth;
    if (_overflow) {
        tabWidth = kTabMinWidth;
        _clipWidth = MAX(0, available - plusWidth - kButtonSize - 8);
    } else {
        CGFloat ideal = count ? (roomNoOverflow - gaps) / count : kTabMaxWidth;
        ideal = MAX(kTabMinWidth, MIN(kTabMaxWidth, floor(ideal)));
        tabWidth = (_frozenTabWidth > 0) ? MIN(_frozenTabWidth, ideal) : ideal;
        _clipWidth = count * tabWidth + gaps;
    }
    _tabWidth = tabWidth;
    _contentWidth = count * tabWidth + gaps;
    CGFloat maxScroll = MAX(0, _contentWidth - _clipWidth);
    if (_revealActive && _activeIndex < count && _overflow) {
        CGFloat left = _activeIndex * (tabWidth + kTabGap);
        CGFloat right = left + tabWidth;
        if (left - 6 < _scrollOffset) _scrollOffset = left - 6;
        else if (right + 6 > _scrollOffset + _clipWidth) _scrollOffset = right + 6 - _clipWidth;
    }
    _revealActive = NO;
    _scrollOffset = MAX(0, MIN(maxScroll, _scrollOffset));

    SetFrame(_tabClip, NSMakeRect(leading, 0, _clipWidth, kStripHeight), NO);
    [self updateFadeMask];
    for (NSUInteger i = 0; i < count; i++) {
        GustTabView *tab = _tabViews[i];
        if (tab == _dragTab && _dragActive) continue;
        NSRect frame = NSMakeRect(i * (tabWidth + kTabGap) - _scrollOffset, kTabTop, tabWidth, kTabHeight);
        BOOL tabAnimated = animated;
        if (tab.isNew) {
            tab.isNew = NO;
            if (animated) {
                tab.frame = NSMakeRect(frame.origin.x, frame.origin.y, 1, frame.size.height);
                tab.alphaValue = 0;
                Animate(0.24, ^{ tab.animator.alphaValue = 1; }, nil);
            } else {
                tab.alphaValue = 1;
            }
        }
        SetFrame(tab, frame, tabAnimated);
    }
    // Buttons that follow the tab strip.
    NSRect plus, list;
    if (_overflow) {
        list = NSMakeRect(leading + _clipWidth + 4, (kStripHeight - kButtonSize) / 2 + 1, kButtonSize, kButtonSize);
        plus = NSMakeRect(NSMaxX(list) + 4, list.origin.y, kButtonSize, kButtonSize);
    } else {
        plus = NSMakeRect(leading + _contentWidth + 4, (kStripHeight - kButtonSize) / 2 + 1, kButtonSize, kButtonSize);
        list = plus;
    }
    _listTabs.hidden = !_overflow;
    SetFrame(_newTab, plus, animated);
    if (_overflow) _listTabs.frame = list;
}

- (void)updateFadeMask {
    BOOL canLeft = _overflow && _scrollOffset > 0.5;
    BOOL canRight = _overflow && _scrollOffset < _contentWidth - _clipWidth - 0.5;
    if (!_overflow) {
        _tabClip.layer.mask = nil;
        _fadeMask = nil;
        return;
    }
    if (!_fadeMask) {
        _fadeMask = [CAGradientLayer layer];
        _fadeMask.startPoint = CGPointMake(0, 0.5);
        _fadeMask.endPoint = CGPointMake(1, 0.5);
        _tabClip.layer.mask = _fadeMask;
    }
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    _fadeMask.frame = _tabClip.bounds;
    CGFloat fade = MIN(0.12, 18.0 / MAX(1, _clipWidth));
    _fadeMask.locations = @[@0, @(fade), @(1 - fade), @1];
    CGColorRef opaque = NSColor.blackColor.CGColor;
    CGColorRef clear = [NSColor.blackColor colorWithAlphaComponent:0].CGColor;
    _fadeMask.colors = @[(__bridge id)(canLeft ? clear : opaque), (__bridge id)opaque, (__bridge id)opaque,
                         (__bridge id)(canRight ? clear : opaque)];
    [CATransaction commit];
}

#pragma mark Tab model

- (void)setTabItems:(NSArray<GustChromeTabItem *> *)items activeIndex:(NSUInteger)activeIndex {
    if (_dragActive) {
        for (GustTabView *tab in _tabViews) if ([items containsObject:tab.item]) [tab refresh];
        _deferredItems = [items copy];
        _deferredActive = activeIndex;
        return;
    }
    _deferredItems = nil;
    BOOL animated = self.window.isVisible && !ReduceMotion();
    NSMutableArray<GustTabView *> *views = [NSMutableArray array];
    BOOL created = NO;
    for (GustChromeTabItem *item in items) {
        GustTabView *view = nil;
        for (GustTabView *candidate in _tabViews) if (candidate.item == item) { view = candidate; break; }
        if (!view) {
            view = [[GustTabView alloc] initWithFrame:NSMakeRect(0, kTabTop, kTabMinWidth, kTabHeight)];
            view.item = item;
            view.owner = self;
            view.isNew = YES;
            [_tabClip addSubview:view];
            created = YES;
        }
        [views addObject:view];
    }
    NSMutableArray<GustTabView *> *removed = [NSMutableArray array];
    for (GustTabView *view in _tabViews) if (![views containsObject:view]) [removed addObject:view];
    BOOL activeChanged = activeIndex != _activeIndex || created;
    BOOL structural = created || removed.count || ![views isEqualToArray:_tabViews];
    _tabViews = views;
    _activeIndex = activeIndex;
    if (created) _frozenTabWidth = 0;
    for (NSUInteger i = 0; i < views.count; i++) {
        GustTabView *view = views[i];
        view.index = i;
        [view refresh];
        [view setSelected:i == activeIndex animated:animated && !view.isNew];
    }
    for (GustTabView *view in removed) [self animateOutTab:view animated:animated];
    if (activeChanged) _revealActive = YES;
    if (structural || activeChanged) [self layoutTabsAnimated:animated];
    if (structural) NSAccessibilityPostNotification(_tabClip, NSAccessibilityLayoutChangedNotification);
}

- (void)animateOutTab:(GustTabView *)view animated:(BOOL)animated {
    view.closing = YES;
    _closingViews = [_closingViews arrayByAddingObject:view];
    void (^finish)(void) = ^{
        [view removeFromSuperview];
        NSMutableArray *remaining = [self->_closingViews mutableCopy];
        [remaining removeObject:view];
        self->_closingViews = remaining;
    };
    if (!animated) { finish(); return; }
    NSRect frame = view.frame;
    Animate(0.2, ^{
        view.animator.alphaValue = 0;
        view.animator.frame = NSMakeRect(frame.origin.x, frame.origin.y, 0, frame.size.height);
    }, finish);
}

#pragma mark Tab owner

- (NSUInteger)indexOfTab:(GustTabView *)tab { return [_tabViews indexOfObject:tab]; }

- (void)tabRequestsClose:(GustTabView *)tab viaButton:(BOOL)button {
    NSUInteger index = [self indexOfTab:tab];
    if (index == NSNotFound) return;
    // Keep tab widths steady while the pointer is over the strip so the next
    // close button lands under the pointer.
    if (button && _tabViews.count > 1 && !_overflow) _frozenTabWidth = tab.frame.size.width;
    [self.delegate chromeView:self didCloseTabAtIndex:index];
}

- (void)tabClipMouseExited {
    if (_frozenTabWidth > 0 && !_dragActive) {
        _frozenTabWidth = 0;
        [self layoutTabsAnimated:YES];
    }
}

- (void)tabClipScrolled:(NSEvent *)event {
    if (!_overflow) return;
    CGFloat dx = event.scrollingDeltaX, dy = event.scrollingDeltaY;
    if (!event.hasPreciseScrollingDeltas) { dx *= 10; dy *= 10; }
    CGFloat delta = fabs(dx) > fabs(dy) ? dx : dy;
    _scrollOffset = MAX(0, MIN(_contentWidth - _clipWidth, _scrollOffset - delta));
    [self layoutTabsAnimated:NO];
}

- (void)tab:(GustTabView *)tab mouseDown:(NSEvent *)event {
    NSUInteger index = [self indexOfTab:tab];
    if (index == NSNotFound) return;
    _dragTab = event ? tab : nil;
    _dragActive = NO;
    _dragFrom = _dragCurrent = index;
    if (event) {
        _dragStart = [_tabClip convertPoint:event.locationInWindow fromView:nil];
        _dragGrab = _dragStart.x - tab.frame.origin.x;
    }
    if (index != _activeIndex) [self.delegate chromeView:self didSelectTabAtIndex:index];
}

- (void)tab:(GustTabView *)tab mouseDragged:(NSEvent *)event {
    if (tab != _dragTab || _tabViews.count < 2) return;
    NSPoint point = [_tabClip convertPoint:event.locationInWindow fromView:nil];
    if (!_dragActive) {
        if (fabs(point.x - _dragStart.x) < 4) return;
        _dragActive = YES;
        [_tabClip addSubview:tab positioned:NSWindowAbove relativeTo:nil];
        [tab setDragging:YES];
        Animate(0.12, ^{ tab.animator.alphaValue = 0.94; }, nil);
    }
    if (_overflow) {
        if (point.x < 24) _scrollOffset -= 10;
        else if (point.x > _clipWidth - 24) _scrollOffset += 10;
        _scrollOffset = MAX(0, MIN(_contentWidth - _clipWidth, _scrollOffset));
    }
    CGFloat x = point.x + _scrollOffset - _dragGrab;
    x = MAX(0, MIN(_contentWidth - _tabWidth, x));
    NSInteger target = (NSInteger)llround(x / (_tabWidth + kTabGap));
    target = MAX(0, MIN((NSInteger)_tabViews.count - 1, target));
    if ((NSUInteger)target != _dragCurrent) {
        [_tabViews removeObjectAtIndex:_dragCurrent];
        [_tabViews insertObject:tab atIndex:(NSUInteger)target];
        _dragCurrent = (NSUInteger)target;
        for (NSUInteger i = 0; i < _tabViews.count; i++) _tabViews[i].index = i;
    }
    tab.frame = NSMakeRect(x - _scrollOffset, kTabTop, _tabWidth, kTabHeight);
    [self layoutTabsAnimated:YES];
}

- (void)tab:(GustTabView *)tab mouseUp:(NSEvent *)event {
    (void)event;
    if (tab != _dragTab) return;
    BOOL wasDragging = _dragActive;
    _dragActive = NO;
    _dragTab = nil;
    if (!wasDragging) return;
    [tab setDragging:NO];
    Animate(0.18, ^{ tab.animator.alphaValue = 1; }, nil);
    [self layoutTabsAnimated:YES];
    for (NSUInteger i = 0; i < _tabViews.count; i++) [_tabViews[i] refresh];
    NSUInteger from = _dragFrom, to = _dragCurrent;
    if (from != to && [self.delegate respondsToSelector:@selector(chromeView:didMoveTabFromIndex:toIndex:)]) {
        [self.delegate chromeView:self didMoveTabFromIndex:from toIndex:to];
    }
    if (_deferredItems) [self setTabItems:_deferredItems activeIndex:_deferredActive];
}

- (NSMenu *)menuForTab:(GustTabView *)tab {
    NSUInteger index = [self indexOfTab:tab];
    NSMenu *menu = [[NSMenu alloc] init];
    NSMenuItem *duplicate = [menu addItemWithTitle:@"Duplicate Tab" action:@selector(contextAction:) keyEquivalent:@""];
    duplicate.tag = GustTabActionDuplicate;
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *close = [menu addItemWithTitle:@"Close Tab" action:@selector(contextClose:) keyEquivalent:@""];
    NSMenuItem *others = [menu addItemWithTitle:@"Close Other Tabs" action:@selector(contextAction:) keyEquivalent:@""];
    others.tag = GustTabActionCloseOthers;
    others.enabled = _tabViews.count > 1;
    NSMenuItem *right = [menu addItemWithTitle:@"Close Tabs to the Right" action:@selector(contextAction:) keyEquivalent:@""];
    right.tag = GustTabActionCloseToRight;
    right.enabled = index + 1 < _tabViews.count;
    for (NSMenuItem *item in menu.itemArray) {
        item.target = self;
        item.representedObject = @(index);
    }
    (void)close;
    return menu;
}
- (void)contextClose:(NSMenuItem *)item {
    NSUInteger index = [item.representedObject unsignedIntegerValue];
    if (index < _tabViews.count) [self.delegate chromeView:self didCloseTabAtIndex:index];
}
- (void)contextAction:(NSMenuItem *)item {
    if ([self.delegate respondsToSelector:@selector(chromeView:didRequestAction:forTabAtIndex:)]) {
        [self.delegate chromeView:self didRequestAction:(GustTabAction)item.tag
                    forTabAtIndex:[item.representedObject unsignedIntegerValue]];
    }
}

- (void)showAllTabs:(NSButton *)sender {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Tabs"];
    for (NSUInteger i = 0; i < _tabViews.count; i++) {
        BOOL placeholder;
        NSString *title = DisplayTitle(_tabViews[i].item, &placeholder);
        NSMenuItem *item = [menu addItemWithTitle:title action:@selector(pickTab:) keyEquivalent:@""];
        item.target = self;
        item.tag = (NSInteger)i;
        item.state = i == _activeIndex ? NSControlStateValueOn : NSControlStateValueOff;
    }
    [menu popUpMenuPositioningItem:nil atLocation:NSMakePoint(0, NSHeight(sender.bounds) + 4) inView:sender];
}
- (void)pickTab:(NSMenuItem *)item { [self.delegate chromeView:self didSelectTabAtIndex:(NSUInteger)item.tag]; }

#pragma mark Window chrome behaviour

- (void)mouseDown:(NSEvent *)event {
    if (event.clickCount == 2) {
        NSString *action = [NSUserDefaults.standardUserDefaults stringForKey:@"AppleActionOnDoubleClick"];
        if ([action isEqualToString:@"Minimize"]) [self.window performMiniaturize:nil];
        else if (![action isEqualToString:@"None"]) [self.window performZoom:nil];
        return;
    }
    [self.window performWindowDragWithEvent:event];
}

- (BOOL)performKeyEquivalent:(NSEvent *)event {
    if (event.type != NSEventTypeKeyDown) return [super performKeyEquivalent:event];
    NSEventModifierFlags mask = NSEventModifierFlagCommand | NSEventModifierFlagShift |
                                NSEventModifierFlagControl | NSEventModifierFlagOption;
    NSEventModifierFlags flags = event.modifierFlags & mask;
    NSUInteger count = _tabViews.count;
    NSString *characters = event.charactersIgnoringModifiers;
    if (flags == NSEventModifierFlagCommand && characters.length == 1) {
        unichar c = [characters characterAtIndex:0];
        if (c == 'j' || c == 'J') {  // Cmd-J; the app menu owns Cmd-Shift-J
            [self toggleDownloadsPanel];
            return YES;
        }
        if (c >= '1' && c <= '9') {
            if (count) {
                NSUInteger index = c == '9' ? count - 1 : (NSUInteger)(c - '1');
                if (index < count && index != _activeIndex) [self.delegate chromeView:self didSelectTabAtIndex:index];
            }
            return YES;
        }
    }
    BOOL next = NO, previous = NO;
    if (event.keyCode == 0x30 && flags == NSEventModifierFlagControl) next = YES;
    else if (event.keyCode == 0x30 && flags == (NSEventModifierFlagControl | NSEventModifierFlagShift)) previous = YES;
    else if (flags == (NSEventModifierFlagCommand | NSEventModifierFlagShift)) {
        if (event.keyCode == 0x1E) next = YES;       // ]
        else if (event.keyCode == 0x21) previous = YES;  // [
    }
    if ((next || previous) && count > 1) {
        NSUInteger index = next ? (_activeIndex + 1) % count : (_activeIndex == 0 ? count - 1 : _activeIndex - 1);
        [self.delegate chromeView:self didSelectTabAtIndex:index];
        return YES;
    }
    return [super performKeyEquivalent:event];
}

#pragma mark Address field

- (BOOL)control:(NSControl *)control textView:(NSTextView *)textView doCommandBySelector:(SEL)command {
    (void)textView;
    if (control != _pill.textField || command != @selector(cancelOperation:)) return NO;
    GustTextField *field = _pill.textField;
    if (![[field.currentEditor string] isEqualToString:field.committedValue]) {
        [field revertToCommittedValue];
    } else if ([self.delegate respondsToSelector:@selector(chromeViewDidCancelAddressEditing:)]) {
        [self.delegate chromeViewDidCancelAddressEditing:self];
    }
    return YES;
}

#pragma mark Downloads

- (void)downloadsDidChange:(GustDownloadEntry *)entry change:(GustDownloadsChange)change {
    NSArray<GustDownloadEntry *> *items = _downloads.items;
    BOOL show = items.count > 0 || _downloadsButtonForced;
    BOOL wasHidden = _downloadsButton.hidden;
    if (show && wasHidden) {
        _downloadsButton.hidden = NO;
        _downloadsButton.alphaValue = 0;
        Animate(0.25, ^{ self->_downloadsButton.animator.alphaValue = 1; }, nil);
        [self setNeedsLayout:YES];
        [self layoutSubtreeIfNeeded];
    } else if (!show && !wasHidden) {
        [_downloadsPopover close];
        _downloadsButton.hidden = YES;
        [self setNeedsLayout:YES];
    }
    int64_t received = 0, total = 0;
    BOOL active = NO, indeterminate = NO;
    for (GustDownloadEntry *item in items) {
        if (item.state != GustDownloadEntryStateInProgress) continue;
        active = YES;
        if (item.bytesTotal > 0) { received += item.bytesReceived; total += item.bytesTotal; }
        else indeterminate = YES;
    }
    _downloadsButton.indeterminate = active && (total == 0 || indeterminate) && total == 0;
    _downloadsButton.progress = (active && total > 0) ? (double)received / (double)total : -1;
    [_downloadsPanel reload];
    [self resizeDownloadsPopover];
    NSString *label = active ? @"Downloads, in progress" : @"Downloads";
    [_downloadsButton setAccessibilityLabel:label];
    if (change == GustDownloadsChangeAdded && entry) {
        [_downloadsButton bounce];
        if (_downloads.opensPanelWhenAdded && self.window.isVisible) [self showDownloadsPanel];
    } else if ((change == GustDownloadsChangeFinished || change == GustDownloadsChangeFailed) && entry &&
               _downloads.showsToasts && !_downloadsPopover.shown) {
        [self showDownloadToastForEntry:entry];
    }
}

- (void)resizeDownloadsPopover {
    if (!_downloadsPopover.shown) return;
    NSSize size = NSMakeSize(kDownloadPanelWidth, [_downloadsPanel preferredHeight]);
    _downloadsPopover.contentSize = size;
}

- (void)downloadsButtonPressed:(id)sender {
    (void)sender;
    [self toggleDownloadsPanel];
}

- (BOOL)downloadsPanelShown { return _downloadsPopover.shown; }

- (void)toggleDownloadsPanel {
    if (_downloadsPopover.shown) { [_downloadsPopover close]; return; }
    if (_downloadsButton.hidden && self.window) {
        // Nothing downloaded yet: show the button for as long as the popover is open.
        _downloadsButtonForced = YES;
        [self downloadsDidChange:nil change:GustDownloadsChangeUpdated];
    }
    [self dismissDownloadToast];
    [self showDownloadsPanel];
}

- (void)showDownloadsPanel {
    if (_downloadsButton.hidden || !self.window) return;
    if (_downloadsPopover.shown) return;
    if (!_downloadsPopover) {
        _downloadsPanel = [[GustDownloadsPanel alloc] init];
        _downloadsPanel.controller = _downloads;
        __weak GustChromeView *weakSelf = self;
        _downloadsPanel.onToggle = ^{ [weakSelf toggleDownloadsPanel]; };
        _downloadsPopover = [[NSPopover alloc] init];
        _downloadsPopover.behavior = NSPopoverBehaviorTransient;
        _downloadsPopover.animates = !ReduceMotion();
        _downloadsPopover.delegate = self;
        _downloadsPopover.contentViewController = _downloadsPanel;
    }
    [self dismissDownloadToast];
    [_downloadsPanel reload];
    _downloadsPopover.contentSize = NSMakeSize(kDownloadPanelWidth, [_downloadsPanel preferredHeight]);
    [_downloadsPopover showRelativeToRect:_downloadsButton.bounds ofView:_downloadsButton preferredEdge:NSRectEdgeMaxY];
}

- (void)popoverDidClose:(NSNotification *)notification {
    (void)notification;
    if (_downloadsButtonForced) {
        _downloadsButtonForced = NO;
        [self downloadsDidChange:nil change:GustDownloadsChangeUpdated];
    }
}

#pragma mark Download toast

- (void)showDownloadToastForEntry:(GustDownloadEntry *)entry {
    NSView *host = self.window.contentView;
    if (!host || !self.window.isVisible) return;
    if (!_toast) {
        _toast = [[GustDownloadToast alloc] initWithFrame:NSMakeRect(0, 0, 330, 52)];
        _toast.autoresizingMask = NSViewMinXMargin | NSViewMaxYMargin;
    }
    __weak GustChromeView *weakSelf = self;
    NSString *identifier = entry.identifier;
    _toast.onReveal = ^{
        GustChromeView *view = weakSelf;
        GustDownloadEntry *current = [view->_downloads entryWithIdentifier:identifier];
        if (current) DispatchDownloadAction(view->_downloads, current, @"reveal");
        [view dismissDownloadToast];
    };
    _toast.onActivate = ^{ [weakSelf toggleDownloadsPanel]; };
    [_toast configureForEntry:entry];
    CGFloat width = 330, height = 52;
    _toast.frame = NSMakeRect(host.bounds.size.width - width - 14, 14, width, height);
    BOOL fresh = _toast.superview != host;
    if (fresh) {
        _toast.alphaValue = 0;
        [host addSubview:_toast positioned:NSWindowAbove relativeTo:nil];
        Animate(0.22, ^{ self->_toast.animator.alphaValue = 1; }, nil);
    } else {
        _toast.alphaValue = 1;
    }
    NSUInteger generation = ++_toastGeneration;
    NSTimeInterval lifetime = entry.state == GustDownloadEntryStateFailed ? 7 : 5;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(lifetime * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
        GustChromeView *view = weakSelf;
        if (view && generation == view->_toastGeneration) [view dismissDownloadToast];
    });
}

- (void)dismissDownloadToast {
    GustDownloadToast *toast = _toast;
    if (!toast.superview) return;
    ++_toastGeneration;
    Animate(0.2, ^{ toast.animator.alphaValue = 0; }, ^{
        if (toast.alphaValue == 0) [toast removeFromSuperview];
    });
}

#pragma mark Accessibility

- (BOOL)isAccessibilityElement { return NO; }
@end

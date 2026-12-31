#import <AppKit/AppKit.h>
#include <stdatomic.h>
#import "../../../native/AnyaAppearance.h"
#import <ApplicationServices/ApplicationServices.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <Vision/Vision.h>
#import <QuartzCore/CADisplayLink.h>

static const int64_t watermark = 0x444F5457494E47;
static NSDictionary<NSString *, id> *entries;
static _Atomic(double) lastHand;
static bool HandHolding(void) { double last = atomic_load(&lastHand); return last > 0 && NSProcessInfo.processInfo.systemUptime-last < 1.5; }

static id AXGet(AXUIElementRef element, CFStringRef key) {
    CFTypeRef value = NULL;
    if (!element || AXUIElementCopyAttributeValue(element, key, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

static NSString *Text(id value) {
    if ([value isKindOfClass:NSString.class]) return value;
    if ([value isKindOfClass:NSNumber.class]) return [value stringValue];
    return @"";
}

static NSDictionary *Bounds(CGRect r) {
    return @{@"left": @(lround(CGRectGetMinX(r))), @"top": @(lround(CGRectGetMinY(r))),
             @"right": @(lround(CGRectGetMaxX(r))), @"bottom": @(lround(CGRectGetMaxY(r)))};
}

static CGRect AXBounds(AXUIElementRef node) {
    id position = AXGet(node, kAXPositionAttribute);
    id size = AXGet(node, kAXSizeAttribute);
    CGPoint p = CGPointZero;
    CGSize s = CGSizeZero;
    if (position && CFGetTypeID((__bridge CFTypeRef)position) == AXValueGetTypeID())
        AXValueGetValue((__bridge AXValueRef)position, kAXValueCGPointType, &p);
    if (size && CFGetTypeID((__bridge CFTypeRef)size) == AXValueGetTypeID())
        AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &s);
    return (CGRect){p,s};
}

static NSArray<NSDictionary *> *Windows(void) {
    NSArray *items = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    NSMutableArray *result = [NSMutableArray array];
    BOOL marked = NO;
    for (NSDictionary *item in items) {
        if ([item[(id)kCGWindowLayer] intValue] != 0) continue;
        pid_t pid = [item[(id)kCGWindowOwnerPID] intValue];
        if (pid == getpid()) continue;
        CGRect rect;
        if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)item[(id)kCGWindowBounds], &rect)
            || rect.size.width <= 2 || rect.size.height <= 2) continue;
        BOOL foreground = !marked && pid == front.processIdentifier;
        marked = marked || foreground;
        NSString *owner = item[(id)kCGWindowOwnerName] ?: @"";
        [result addObject:@{@"hwnd": item[(id)kCGWindowNumber], @"pid": @(pid),
            @"title": item[(id)kCGWindowName] ?: owner, @"process_name": owner, @"class_name": @"AXWindow",
            @"rect": Bounds(rect), @"is_minimized": @NO, @"is_maximized": @NO,
            @"is_foreground": @(foreground)}];
    }
    return result;
}

static NSDictionary *FindWindow(NSArray<NSDictionary *> *windows, intptr_t number) {
    for (NSDictionary *item in windows) {
        if (number ? [item[@"hwnd"] longLongValue] == number : [item[@"is_foreground"] boolValue]) return item;
    }
    return nil;
}

static id WindowElement(NSDictionary *info) {
    if (!info) return nil;
    AXUIElementRef app = AXUIElementCreateApplication([info[@"pid"] intValue]);
    AXUIElementSetMessagingTimeout(app, 0.25);
    id focused = AXGet(app, kAXFocusedWindowAttribute);
    NSArray *list = AXGet(app, kAXWindowsAttribute);
    CFRelease(app);
    for (id element in list) {
        NSDictionary *box = Bounds(AXBounds((__bridge AXUIElementRef)element));
        if ([box isEqual:info[@"rect"]]) return element;
    }
    return [info[@"is_foreground"] boolValue] ? focused : nil;
}

static char *JSON(id object) {
    NSData *data = object ? [NSJSONSerialization dataWithJSONObject:object options:0 error:nil] : nil;
    if (!data) return NULL;
    char *bytes = malloc(data.length + 1);
    if (!bytes) return NULL;
    memcpy(bytes, data.bytes, data.length);
    bytes[data.length] = 0;
    return bytes;
}

int press_permissions(void) {
    return (AXIsProcessTrusted() ? 1 : 0) | (CGPreflightScreenCaptureAccess() ? 2 : 0);
}

char *press_windows(void) {
    @autoreleasepool { return JSON(Windows()); }
}

static void ReadNodes(id element, NSMutableArray *nodes, NSMutableDictionary *map,
                      NSMutableSet *seen, size_t maximum, size_t *walked, size_t depth) {
    if (!element || nodes.count >= maximum || *walked >= maximum * 3 || depth >= 16
        || [seen containsObject:element]) return;
    [seen addObject:element];
    *walked += 1;
    AXUIElementRef node = (__bridge AXUIElementRef)element;
    static NSDictionary *roles;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        roles = @{@"AXButton":@"btn", @"AXLink":@"link", @"AXTextField":@"edit",
                  @"AXTextArea":@"edit", @"AXCheckBox":@"chk", @"AXRadioButton":@"rad",
                  @"AXMenuItem":@"menu", @"AXPopUpButton":@"combo", @"AXTab":@"tab",
                  @"AXStaticText":@"text", @"AXRow":@"item", @"AXSlider":@"slider"};
    });
    NSString *role = Text(AXGet(node, kAXRoleAttribute));
    NSString *name = Text(AXGet(node, kAXTitleAttribute));
    if (!name.length) name = Text(AXGet(node, kAXDescriptionAttribute));
    NSString *value = Text(AXGet(node, kAXValueAttribute));
    if ([Text(AXGet(node, kAXSubroleAttribute)) isEqual:@"AXSecureTextField"]) value = @"";
    if ([role isEqual:@"AXStaticText"] && !name.length) name = value;
    NSMutableArray *actions = [NSMutableArray array];
    CFArrayRef nativeActions = NULL;
    if (AXUIElementCopyActionNames(node, &nativeActions) == kAXErrorSuccess) {
        NSArray *list = CFBridgingRelease(nativeActions);
        if ([list containsObject:(id)kAXPressAction]) [actions addObject:@"invoke"];
    }
    Boolean writable = false;
    if (AXUIElementIsAttributeSettable(node, kAXValueAttribute, &writable) == kAXErrorSuccess && writable)
        [actions addObject:@"value"];
    if ([role isEqual:@"AXCheckBox"]) [actions addObject:@"toggle"];
    if ([role isEqual:@"AXRadioButton"] || [role isEqual:@"AXTab"]) [actions addObject:@"select"];
    CGRect rect = AXBounds(node);
    if ((name.length || value.length || actions.count) && !CGRectIsEmpty(rect)) {
        NSString *key = [NSString stringWithFormat:@"e%lu", (unsigned long)(nodes.count + 1)];
        map[key] = element;
        id enabled = AXGet(node, kAXEnabledAttribute);
        [nodes addObject:@{@"id": key, @"role": roles[role] ?: role, @"name": name,
            @"automation_id": Text(AXGet(node, kAXIdentifierAttribute)), @"value": value.length ? value : NSNull.null,
            @"state": NSNull.null, @"rect": Bounds(rect), @"actions": actions,
            @"has_focus": @([AXGet(node, kAXFocusedAttribute) boolValue]),
            @"is_enabled": @(!enabled || [enabled boolValue])}];
    }
    for (id child in AXGet(node, kAXChildrenAttribute)) {
        if (nodes.count >= maximum || *walked >= maximum * 3) break;
        ReadNodes(child, nodes, map, seen, maximum, walked, depth + 1);
    }
}

char *press_snapshot(intptr_t number, size_t maximum, bool keep) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return NULL;
        NSArray *windows = Windows();
        NSDictionary *window = FindWindow(windows, number);
        if (!window) return NULL;
        id element = WindowElement(window);
        if (!element) return NULL;
        NSMutableArray *nodes = [NSMutableArray array];
        NSMutableDictionary *map = [NSMutableDictionary dictionary];
        size_t walked = 0;
        ReadNodes(element, nodes, map, [NSMutableSet set], maximum, &walked, 0);
        if (keep) entries = [map copy];
        return JSON(@{@"window": window, @"open_windows": windows, @"browser_tabs": @[],
                      @"nodes": nodes, @"captured_ms": @0, @"is_sparse": @(nodes.count < 5)});
    }
}

bool press_ax_action(const char *idBytes, const char *actionBytes, const char *valueBytes) {
    @autoreleasepool {
        if (HandHolding()) return false;
        id element = entries[@(idBytes)];
        if (!element) return false;
        AXUIElementRef node = (__bridge AXUIElementRef)element;
        NSString *action = @(actionBytes);
        if ([action isEqual:@"set"]) {
            return AXUIElementSetAttributeValue(node, kAXValueAttribute, (__bridge CFStringRef)@(valueBytes)) == kAXErrorSuccess;
        }
        if ([action isEqual:@"focus"]) {
            return AXUIElementSetAttributeValue(node, kAXFocusedAttribute, kCFBooleanTrue) == kAXErrorSuccess;
        }
        if ([action isEqual:@"expand"] || [action isEqual:@"collapse"]) {
            CFBooleanRef value = [action isEqual:@"expand"] ? kCFBooleanTrue : kCFBooleanFalse;
            return AXUIElementSetAttributeValue(node, kAXExpandedAttribute, value) == kAXErrorSuccess;
        }
        return AXUIElementPerformAction(node, kAXPressAction) == kAXErrorSuccess;
    }
}

bool press_window_action(intptr_t number, int action) {
    @autoreleasepool {
        NSDictionary *window = FindWindow(Windows(), number);
        if (!window) return false;
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:[window[@"pid"] intValue]];
        id element = WindowElement(window);
        AXUIElementRef node = (__bridge AXUIElementRef)element;
        if (!element) return false;
        if (action == 0) {
            [app activateWithOptions:0];
            return AXUIElementPerformAction(node, kAXRaiseAction) == kAXErrorSuccess;
        }
        if (action == 1 || action == 3) {
            return AXUIElementSetAttributeValue(node, kAXMinimizedAttribute,
                       action == 1 ? kCFBooleanTrue : kCFBooleanFalse) == kAXErrorSuccess;
        }
        id button = AXGet(node, action == 2 ? kAXZoomButtonAttribute : kAXCloseButtonAttribute);
        return button && AXUIElementPerformAction((__bridge AXUIElementRef)button, kAXPressAction) == kAXErrorSuccess;
    }
}

void press_display_bounds(int *rect) {
    CGRect box = CGDisplayBounds(CGMainDisplayID());
    rect[0] = (int)box.origin.x;
    rect[1] = (int)box.origin.y;
    rect[2] = (int)box.size.width;
    rect[3] = (int)box.size.height;
}

bool press_grab(intptr_t number, int x, int y, int w, int h, int width, int height, uint8_t *pixels) {
    @autoreleasepool {
        if (!CGPreflightScreenCaptureAccess() || width < 1 || height < 1) return false;
        dispatch_semaphore_t shareDone = dispatch_semaphore_create(0);
        __block SCShareableContent *content;
        [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES
            completionHandler:^(SCShareableContent *value, NSError *error) {
                (void)error;
                content = value;
                dispatch_semaphore_signal(shareDone);
            }];
        if (dispatch_semaphore_wait(shareDone, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC))) return false;
        SCContentFilter *filter = nil;
        SCStreamConfiguration *config = [SCStreamConfiguration new];
        if (number > 0) {
            for (SCWindow *item in content.windows) {
                if ((intptr_t)item.windowID != number) continue;
                filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:item];
                break;
            }
        }
        if (!filter) {
            NSMutableArray *skip = [NSMutableArray array];
            for (SCWindow *item in content.windows) {
                if (item.owningApplication.processID == getpid()) [skip addObject:item];
            }
            CGRect region = CGRectMake(x,y,w,h);
            for (SCDisplay *display in content.displays) {
                if (!CGRectContainsRect(display.frame, region)) continue;
                filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:skip];
                config.sourceRect = CGRectOffset(region, -display.frame.origin.x, -display.frame.origin.y);
                break;
            }
        }
        if (!filter) return false;
        config.width = width;
        config.height = height;
        config.showsCursor = NO;
        config.ignoreShadowsSingleWindow = YES;
        dispatch_semaphore_t frameDone = dispatch_semaphore_create(0);
        __block id captured;
        [SCScreenshotManager captureImageWithFilter:filter configuration:config
            completionHandler:^(CGImageRef image, NSError *error) {
                (void)error;
                if (image) captured = (__bridge id)image;
                dispatch_semaphore_signal(frameDone);
            }];
        if (dispatch_semaphore_wait(frameDone, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC)) || !captured) return false;
        CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef target = CGBitmapContextCreate(pixels,width,height,8,width*4,color,
            kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
        CGColorSpaceRelease(color);
        if (!target) return false;
        CGContextDrawImage(target, CGRectMake(0,0,width,height), (__bridge CGImageRef)captured);
        CGContextRelease(target);
        return true;
    }
}

static bool Post(CGEventRef event, CGEventFlags flags) {
    if (!event) return false;
    CGEventSetIntegerValueField(event, kCGEventSourceUserData, watermark);
    CGEventSetFlags(event, flags);
    CGEventPost(kCGHIDEventTap, event);
    CFRelease(event);
    return true;
}

bool press_mouse(int kind, int button, int x, int y, int clicks, uint64_t flags) {
    if (!CGPreflightPostEventAccess()) return false;
    static const CGEventType kinds[3][4] = {
        { kCGEventMouseMoved, kCGEventLeftMouseDown, kCGEventLeftMouseUp, kCGEventLeftMouseDragged },
        { kCGEventMouseMoved, kCGEventRightMouseDown, kCGEventRightMouseUp, kCGEventRightMouseDragged },
        { kCGEventMouseMoved, kCGEventOtherMouseDown, kCGEventOtherMouseUp, kCGEventOtherMouseDragged }
    };
    if (kind < 0 || kind > 3 || button < 0 || button > 2) return false;
    CGEventRef event = CGEventCreateMouseEvent(NULL, kinds[button][kind], CGPointMake(x,y), button);
    if (event && clicks > 0) CGEventSetIntegerValueField(event, kCGMouseEventClickState, clicks);
    if (kind != 2 && HandHolding()) { if (event) CFRelease(event); return false; }
    return Post(event, flags);
}

bool press_scroll(int dx, int dy) {
    return !HandHolding() && CGPreflightPostEventAccess() && Post(CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitLine, 2, dy, dx), 0);
}

bool press_key(uint16_t code, bool down, uint64_t flags, const uint16_t *text, size_t length) {
    if (!CGPreflightPostEventAccess() || (down && HandHolding())) return false;
    CGEventRef event = CGEventCreateKeyboardEvent(NULL, code, down);
    if (event && length) CGEventKeyboardSetUnicodeString(event, length, text);
    return Post(event, flags);
}

bool press_mark_fixture(void) {
    CGEventRef event = CGEventCreate(NULL);
    if (!event) return false;
    bool clean = CGEventGetIntegerValueField(event, kCGEventSourceUserData) != watermark;
    CGEventSetIntegerValueField(event, kCGEventSourceUserData, watermark);
    bool marked = CGEventGetIntegerValueField(event, kCGEventSourceUserData) == watermark;
    CFRelease(event);
    return clean && marked;
}

bool press_clip_files(const char *json) {
    @autoreleasepool {
        NSData *data = [@(json) dataUsingEncoding:NSUTF8StringEncoding];
        NSArray *names = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        if (!names.count) return false;
        NSMutableArray *items = [NSMutableArray array];
        for (NSString *name in names) [items addObject:[NSURL fileURLWithPath:name]];
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        return [board writeObjects:items];
    }
}

static NSPanel *MarkPanel(void) {
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:NSZeroRect
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.ignoresMouseEvents = YES;
    panel.level = NSStatusWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    return panel;
}

void press_overlay(const uint8_t *bytes, size_t length, int x, int y, int width, int height) {
    @autoreleasepool {
        NSData *data = length ? [NSData dataWithBytes:bytes length:length] : nil;
        dispatch_async(dispatch_get_main_queue(), ^{
            static NSPanel *panel;
            if (!data) {
                [panel orderOut:nil];
                return;
            }
            if (!panel) panel = MarkPanel();
            NSImageView *image = [[NSImageView alloc] initWithFrame:NSMakeRect(0,0,width,height)];
            image.image = [[NSImage alloc] initWithData:data];
            image.imageScaling = NSImageScaleAxesIndependently;
            panel.contentView = image;
            CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
            [panel setFrame:NSMakeRect(x,top-y-height,width,height) display:YES];
            [panel orderFrontRegardless];
        });
    }
}


@interface CursorView : NSView
@property NSString *caption;
@property double pulseStart;
@property NSPoint from, target;
@property double start, duration;
@property CADisplayLink *clock;
@end

static NSPanel *sweepPanel;
static CursorView *sweepView;

@implementation CursorView
- (void)tick:(CADisplayLink *)link {
    double now = NSProcessInfo.processInfo.systemUptime;
    double elapsed = now - self.start;
    if (self.duration > 0) {
        double t = MIN(1, MAX(0, elapsed / self.duration));
        double ease = t*t*t*(10 + t*(-15 + 6*t));
        [self.window setFrameOrigin:NSMakePoint(
            self.from.x + (self.target.x - self.from.x)*ease,
            self.from.y + (self.target.y - self.from.y)*ease)];
        if (t >= 1) self.duration = 0;
    }
    if (self.pulseStart && now >= self.pulseStart) {
        if (now - self.pulseStart >= 0.65) self.pulseStart = 0;
        self.needsDisplay = YES;
    }
    if (elapsed > 2.3) self.window.alphaValue = MAX(0, (2.8-elapsed)*2);
    if (elapsed >= 2.8) {
        [link invalidate];
        self.clock = nil;
        [self.window orderOut:nil];
    }
}
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    double phase = MIN(1, (NSProcessInfo.processInfo.systemUptime-self.pulseStart)/0.65);
    if (self.pulseStart && phase >= 0 && phase < 1) {
        [[NSColor colorWithSRGBRed:0.45 green:0.86 blue:1 alpha:(1-phase)*0.7] setStroke];
        CGFloat radius = 6+phase*20;
        NSBezierPath *ring = [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(30-radius,60-radius,radius*2,radius*2)];
        ring.lineWidth = 2;
        [ring stroke];
    }
    AnyaDrawPointer(NSMakeRect(28,30,32,34),YES);
    if (self.caption.length) {
        NSRect label = NSMakeRect(61,19,MIN(210,self.caption.length*7.5+22),27);
        [[NSColor colorWithWhite:0.98 alpha:0.97] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:label xRadius:13 yRadius:13] fill];
        NSMutableParagraphStyle *paragraph = [NSMutableParagraphStyle new];
        paragraph.lineBreakMode = NSLineBreakByTruncatingTail;
        [self.caption drawInRect:NSInsetRect(label,10,5) withAttributes:@{
            NSFontAttributeName:[NSFont fontWithName:@"AtkinsonHyperlegible-Regular" size:13] ?: [NSFont systemFontOfSize:13],
            NSForegroundColorAttributeName:[NSColor colorWithWhite:0.07 alpha:1], NSParagraphStyleAttributeName:paragraph}];
    }
}
@end

void press_cursor_motion(const char *caption, int x, int y, uint64_t duration, bool ripple) {
    @autoreleasepool {
        NSString *label = caption ? @(caption) : nil;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!label) {
                [sweepView.clock invalidate];
                sweepView.clock = nil;
                [sweepPanel orderOut:nil];
                return;
            }
            if (!sweepPanel) {
                sweepPanel = MarkPanel();
                sweepView = [[CursorView alloc] initWithFrame:NSMakeRect(0,0,290,92)];
                sweepPanel.contentView = sweepView;
            }
            // Quartz uses the top left of the main display, AppKit the bottom left.
            // Keep the hotspot (30,60) fixed for gestures, glides and the click pulse.
            NSPoint target = NSMakePoint(x-30,NSMaxY(NSScreen.screens.firstObject.frame)-y-60);
            NSPoint pointer = NSEvent.mouseLocation;
            NSPoint from = sweepPanel.visible ? sweepPanel.frame.origin :
                NSMakePoint(pointer.x-30,pointer.y-60);
            BOOL reduce = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
            double distance = hypot(target.x-from.x, target.y-from.y);
            double seconds = reduce || distance < 1 ? 0 :
                MIN(MIN(duration,1000)/1000.0, 0.055 + distance/3000.0);
            sweepView.from = from;
            sweepView.target = target;
            sweepView.start = NSProcessInfo.processInfo.systemUptime;
            sweepView.duration = seconds;
            sweepView.pulseStart = ripple && !reduce ? sweepView.start + seconds : 0;
            sweepView.caption = label;
            sweepView.needsDisplay = YES;
            sweepPanel.alphaValue = 1;
            NSPoint origin = seconds > 0 ? from : target;
            [sweepPanel setFrame:NSMakeRect(origin.x,origin.y,290,92) display:NO];
            if (!sweepPanel.visible) [sweepPanel orderFrontRegardless];
            if (!sweepView.clock) {
                sweepView.clock = [sweepPanel displayLinkWithTarget:sweepView selector:@selector(tick:)];
                [sweepView.clock addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
            }
        });
    }
}
void press_cursor(const char *caption, int x, int y) {
    press_cursor_motion(caption,x,y,0,false);
}

static void (*handCallback)(int);
static CFMachPortRef handTap;
static CFRunLoopSourceRef handSource;
static double lastEscape;
static double Now(void) { return NSProcessInfo.processInfo.systemUptime; }

static CGEventRef ObserveHand(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *context) {
    (void)proxy; (void)context;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        if (handTap) CGEventTapEnable(handTap, true);
        return event;
    }
    if (CGEventGetIntegerValueField(event,kCGEventSourceUserData) == watermark) return event;
    double now = Now();
    if (type == kCGEventKeyDown && CGEventGetIntegerValueField(event,kCGKeyboardEventKeycode) == 53
        && !CGEventGetIntegerValueField(event,kCGKeyboardEventAutorepeat)) {
        if (lastEscape > 0 && now-lastEscape <= 1.0 && handCallback) handCallback(2);
        lastEscape = now;
    }
    atomic_store(&lastHand, now);
    if (handCallback) handCallback(1);
    return event;
}

bool press_observe_hand(void (*callback)(int)) {
    if (handTap) return true;
    handCallback = callback;
    CGEventMask mask = CGEventMaskBit(kCGEventMouseMoved) | CGEventMaskBit(kCGEventLeftMouseDown)
        | CGEventMaskBit(kCGEventRightMouseDown) | CGEventMaskBit(kCGEventOtherMouseDown)
        | CGEventMaskBit(kCGEventKeyDown) | CGEventMaskBit(kCGEventScrollWheel);
    handTap = CGEventTapCreate(kCGSessionEventTap,kCGHeadInsertEventTap,kCGEventTapOptionListenOnly,
        mask,ObserveHand,NULL);
    if (!handTap) return false;
    handSource = CFMachPortCreateRunLoopSource(NULL,handTap,0);
    CFRunLoopAddSource(CFRunLoopGetMain(),handSource,kCFRunLoopCommonModes);
    CGEventTapEnable(handTap,true);
    return true;
}

void press_end_hand(void) {
    if (handTap) {
        CGEventTapEnable(handTap,false);
        CFRunLoopRemoveSource(CFRunLoopGetMain(),handSource,kCFRunLoopCommonModes);
        CFRelease(handSource);
        CFRelease(handTap);
        handSource = NULL;
        handTap = NULL;
    }
    handCallback = NULL;
}

// Vision OCR stays on-device. Coordinates are normalized to the attached image,
// with a top-left origin; accessibility bounds remain the preferred click targets.
char *press_ocr(const uint8_t *bytes, size_t length) {
    @autoreleasepool {
        NSData *data=[NSData dataWithBytes:bytes length:length];
        VNRecognizeTextRequest *request=[VNRecognizeTextRequest new];
        request.recognitionLevel=VNRequestTextRecognitionLevelAccurate;
        request.usesLanguageCorrection=NO;
        VNImageRequestHandler *handler=[[VNImageRequestHandler alloc] initWithData:data options:@{}];
        NSError *error=nil;
        if (![handler performRequests:@[request] error:&error]) return NULL;
        NSMutableArray *lines=[NSMutableArray new];
        for (VNRecognizedTextObservation *observation in request.results) {
            VNRecognizedText *text=[observation topCandidates:1].firstObject;
            if (!text.string.length) continue;
            CGRect box=observation.boundingBox;
            [lines addObject:@{@"text":text.string,@"box":@[@(box.origin.x),@(1-box.origin.y-box.size.height),@(box.size.width),@(box.size.height)]}];
            if (lines.count>=160) break;
        }
        NSData *json=[NSJSONSerialization dataWithJSONObject:lines options:0 error:nil];
        return json?strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String):NULL;
    }
}

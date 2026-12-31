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

#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#import <CoreText/CoreText.h>
#import <AVFoundation/AVFoundation.h>
#import "../../../native/AnyaAppearance.h"

typedef void (*Action)(int, const char *);
static Action dispatchAction;

static NSFont *Typeface(NSString *family, CGFloat size) {
    return [NSFont fontWithName:family size:size] ?: [NSFont systemFontOfSize:size];
}

@interface CompanionPanel : NSPanel
@end
@implementation CompanionPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end


@interface PassiveLabel : NSTextField
@end
@implementation PassiveLabel
- (NSView *)hitTest:(NSPoint)point { (void)point; return nil; }
@end

@interface CompanionView : NSView
@property NSImage *portrait;
@property NSString *status;
@property double amplitude;
@property BOOL recording;

@property (copy) void (^singleTap)(void);
@property (copy) void (^doubleTap)(void);
@end
@implementation CompanionView
- (BOOL)mouseDownCanMoveWindow { return YES; }
- (void)mouseDown:(NSEvent *)event {
    if (event.clickCount == 2 && self.doubleTap) self.doubleTap();
    else if (self.singleTap) self.singleTap();
}
- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    CGFloat energy=self.recording?MIN(1,self.amplitude*12):0;
    if ([self.status isEqual:@"Speaking"]) energy=0.3+sin(NSProcessInfo.processInfo.systemUptime*8)*0.2;
    BOOL reduce = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion;
    BOOL muted = !self.recording && ![self.status isEqual:@"Speaking"];
    NSRect box = NSMakeRect(NSMidX(self.bounds)-22,NSHeight(self.bounds)-46,44,44);
    if (!self.portrait) {
        AnyaDrawCompanion(box, reduce || muted ? 0 : NSProcessInfo.processInfo.systemUptime,
                          reduce ? 0 : energy, muted, NO);
        return;
    }
    NSBezierPath *rim = [NSBezierPath bezierPathWithOvalInRect:box];
    [NSGraphicsContext saveGraphicsState];
    [rim addClip];
    NSGraphicsContext.currentContext.imageInterpolation = NSImageInterpolationHigh;
    [self.portrait drawInRect:box fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:1];
    [NSGraphicsContext restoreGraphicsState];
    [NSColor.whiteColor setStroke];
    rim.lineWidth = 1.5;
    [rim stroke];
    if (muted) {
        NSRect badge = NSMakeRect(NSMaxX(box)-14,NSMinY(box),14,14);
        [AnyaColor(0x443567) setFill];
        [[NSBezierPath bezierPathWithOvalInRect:badge] fill];
        [NSColor.whiteColor setFill];
        for (CGFloat offset = 4; offset <= 8; offset += 4)
            NSRectFill(NSMakeRect(NSMinX(badge)+offset,NSMinY(badge)+4,2,6));
    } else {
        [AnyaColor(0x9c72ea) setStroke];
        rim.lineWidth = reduce ? 1.5 : 1 + energy*2.5;
        [rim stroke];
    }
}
@end

@interface PanelController : NSObject <NSTextFieldDelegate>
@property CompanionPanel *panel;
@property CompanionView *view;
@property NSButton *mic;
@property NSButton *expand;
@property NSGlassEffectView *detailGlass;
@property NSGlassEffectView *inputGlass;
@property BOOL taskActive;
@property BOOL voiceError;
@property double replyUntil;
@property NSString *replyText;

@property NSTextField *input;
@property NSStatusItem *tray;
@property NSWindow *settings;
@property NSWindow *trace;
@property NSTextView *traceText;
@property NSTextField *permissionStatus;
@property NSButton *accessHelp;
@property NSButton *relaunchButton;
@property BOOL relaunch;
@property NSPopUpButton *provider;
@property NSComboBox *model;
@property NSTextField *statusLabel;
@property NSTextField *feedback;
@property NSPopUpButton *voiceChoice;
@property NSSlider *voiceSpeed;
@property NSSlider *glide;
@property NSButton *interruptible;
@property NSTextField *endpoint;
@property NSSecureTextField *apiKey;
@property NSButton *visionInput;
@property NSButton *refreshModels;
@property NSButton *testConnection;
@property NSTextField *connectionStatus;
@property NSUInteger connectionRequest;

@property NSTextField *message;
@property NSTextField *usage;
@property NSString *product;
@property NSString *activeConnection;
@property BOOL expanded;
@property NSTimeInterval lastEscape;
@property id escapeMonitor;
@property EventHotKeyRef shortcut;
@property EventHandlerRef shortcutHandler;
@end

static OSStatus Shortcut(EventHandlerCallRef next, EventRef event, void *context) {
    (void)next;
    EventHotKeyID hotkey;
    if (GetEventParameter(event,kEventParamDirectObject,typeEventHotKeyID,NULL,sizeof hotkey,NULL,&hotkey)!=noErr
        || hotkey.signature != 'PRSS') return eventNotHandledErr;
    PanelController *controller = (__bridge PanelController *)context;
    [controller performSelector:@selector(toggleMic:) withObject:nil];
    return noErr;
}

@implementation PanelController
- (NSButton *)button:(NSString *)label action:(SEL)action frame:(NSRect)frame {
    NSButton *button = [NSButton buttonWithTitle:label target:self action:action];
    button.frame = frame;
    button.font = Typeface(@"AtkinsonHyperlegible-Regular",13);
    button.bezelStyle = NSBezelStyleRounded;
    return button;
}
- (void)start {
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    NSArray *families = @[@"Atkinson-Regular",@"Atkinson-Bold",@"PlexMono-Regular"];
    for (NSString *family in families) {
        NSURL *url = [NSBundle.mainBundle URLForResource:family withExtension:@"ttf" subdirectory:@"Type"];
        if (url) CTFontManagerRegisterFontsForURL((__bridge CFURLRef)url,kCTFontManagerScopeProcess,NULL);
    }
    NSRect desktop = NSScreen.mainScreen.visibleFrame;
    NSRect frame = NSMakeRect(NSMidX(desktop)-24, NSMaxY(desktop)-60, 48, 48);
    self.panel = [[CompanionPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless|NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    self.panel.backgroundColor = NSColor.clearColor;
    self.panel.opaque = NO;
    self.panel.level = NSFloatingWindowLevel;
    self.panel.hasShadow = NO;
    self.panel.movableByWindowBackground = YES;
    self.panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces|NSWindowCollectionBehaviorFullScreenAuxiliary;
    self.panel.title = self.product;
    self.panel.accessibilityLabel = @"Anya voice controls. Double-click to type.";
    self.view = [[CompanionView alloc] initWithFrame:NSMakeRect(0,0,48,48)];
    self.view.portrait = [NSImage imageNamed:@"anya-avatar"];
    self.view.status = @"Starting";
    self.panel.contentView = self.view;
    __weak PanelController *tapOwner=self;
    self.view.doubleTap=^{ [tapOwner toggleInput:nil]; };
    self.view.singleTap=^{ tapOwner.replyUntil=NSProcessInfo.processInfo.systemUptime+8; tapOwner.replyText=tapOwner.view.recording?@"Listening. Double-click to type. Right-click for settings.":@"Microphone is paused. Use the play button to resume."; [tapOwner layoutControls]; };
    NSMenu *context=[NSMenu new];
    for (NSArray *entry in @[@[@"Local mode · Offline",NSStringFromSelector(@selector(localMode:))],@[@"Online mode · ChatGPT",NSStringFromSelector(@selector(onlineMode:))],@[@"Settings…",NSStringFromSelector(@selector(showSettings:))],@[@"Pause / resume microphone",NSStringFromSelector(@selector(toggleMic:))],@[@"Type…",NSStringFromSelector(@selector(toggleInput:))],@[@"Stop task and microphone",NSStringFromSelector(@selector(stop:))]]) {
        NSMenuItem *item=[context addItemWithTitle:entry[0] action:NSSelectorFromString(entry[1]) keyEquivalent:@""];item.target=self;
    }
    self.view.menu=context;
    self.view.toolTip=@"Double-click to type. Settings are in the Anya menu bar icon.";
    self.detailGlass=[[NSGlassEffectView alloc] initWithFrame:NSMakeRect(22,3,256,82)];
    self.detailGlass.style=NSGlassEffectViewStyleRegular;
    self.detailGlass.cornerRadius=22;
    self.detailGlass.tintColor=[NSColor colorWithWhite:1 alpha:0.12];
    self.detailGlass.contentView=[[NSView alloc] initWithFrame:self.detailGlass.bounds];
    self.detailGlass.hidden=YES;
    [self.view addSubview:self.detailGlass];
    self.statusLabel = [PassiveLabel labelWithString:@"Starting…"];
    self.statusLabel.font=[NSFont systemFontOfSize:15 weight:NSFontWeightMedium];
    self.statusLabel.textColor=NSColor.labelColor;
    self.statusLabel.frame=NSMakeRect(16,53,190,22);
    self.statusLabel.lineBreakMode=NSLineBreakByTruncatingTail;
    [self.detailGlass.contentView addSubview:self.statusLabel];
    self.mic=[NSButton buttonWithImage:[NSImage imageWithSystemSymbolName:@"stop.circle.fill" accessibilityDescription:@"Stop listening and cancel task"] target:self action:@selector(stop:)];
    self.mic.frame=NSMakeRect(214,50,26,26);
    self.mic.bordered=NO;
    self.mic.imageScaling=NSImageScaleProportionallyUpOrDown;
    self.mic.contentTintColor=NSColor.labelColor;
    [self.detailGlass.contentView addSubview:self.mic];
    self.feedback=[PassiveLabel wrappingLabelWithString:@""];
    self.feedback.font=[NSFont systemFontOfSize:12];
    self.feedback.textColor=NSColor.secondaryLabelColor;
    self.feedback.lineBreakMode=NSLineBreakByTruncatingTail;
    self.feedback.maximumNumberOfLines=2;
    self.feedback.frame=NSMakeRect(16,12,224,36);
    [self.detailGlass.contentView addSubview:self.feedback];
    self.inputGlass=[[NSGlassEffectView alloc] initWithFrame:NSMakeRect(12,5,276,43)];
    self.inputGlass.style=NSGlassEffectViewStyleRegular;
    self.inputGlass.cornerRadius=21;
    self.inputGlass.contentView=[[NSView alloc] initWithFrame:self.inputGlass.bounds];
    self.inputGlass.hidden=YES;
    [self.view addSubview:self.inputGlass];
    self.input=[[NSTextField alloc] initWithFrame:NSMakeRect(13,8,250,27)];
    self.input.placeholderString=@"Ask Anya…";
    self.input.font=[NSFont systemFontOfSize:14];
    self.input.bordered=NO; self.input.drawsBackground=NO; self.input.focusRingType=NSFocusRingTypeNone;
    self.input.target=self; self.input.action=@selector(submit:);
    [self.input setAccessibilityLabel:@"Type an instruction to Anya"];
    [self.inputGlass.contentView addSubview:self.input];
    [self.panel orderFrontRegardless];
    self.tray = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    NSImage *mark = [[NSImage alloc] initWithContentsOfURL:[NSBundle.mainBundle URLForResource:@"tray-template" withExtension:@"png"]];
    mark.template = YES;
    mark.size = NSMakeSize(18,18);
    self.tray.button.image = mark;
    if (!mark) self.tray.button.title = @"●";
    [self.tray.button setAccessibilityLabel:self.product];
    NSMenu *menu = [NSMenu new];
    for (NSArray *entry in @[@[@"Stop task and microphone",NSStringFromSelector(@selector(stop:))],@[@"Show controls",NSStringFromSelector(@selector(showPanel:))],
                             @[@"Type an instruction…",NSStringFromSelector(@selector(toggleInput:))],
                             @[@"Pause or resume listening",NSStringFromSelector(@selector(toggleMic:))],
                             @[@"Local mode · Offline",NSStringFromSelector(@selector(localMode:))],@[@"Online mode · ChatGPT",NSStringFromSelector(@selector(onlineMode:))],@[@"Settings…",NSStringFromSelector(@selector(showSettings:))],
                             @[@"Quit",NSStringFromSelector(@selector(quit:))]]) {
        NSMenuItem *item = [menu addItemWithTitle:entry[0] action:NSSelectorFromString(entry[1]) keyEquivalent:@""];
        item.target = self;
    }
    self.tray.menu = menu;
    EventTypeSpec type = {kEventClassKeyboard,kEventHotKeyPressed};
    if (InstallApplicationEventHandler(Shortcut,1,&type,(__bridge void *)self,&_shortcutHandler)==noErr) {
        RegisterEventHotKey(kVK_Space,optionKey|shiftKey,(EventHotKeyID){'PRSS',1},
            GetApplicationEventTarget(),0,&_shortcut);
    }
    __weak PanelController *weakSelf = self;
    self.escapeMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event) {
        PanelController *owner = weakSelf;
        if (event.keyCode==kVK_Escape && !event.isARepeat) {
            NSTimeInterval last = owner.lastEscape;
            owner.lastEscape = event.timestamp;
            if (last > 0 && event.timestamp-last <= 1.0) [owner stop:nil];
        }
        return event;
    }];
    if (!AXIsProcessTrusted() || !CGPreflightScreenCaptureAccess()) [self showSettings:nil];
    if (![NSUserDefaults.standardUserDefaults boolForKey:@"MicrophonePaused"])
        [self toggleMic:nil];
}
- (void)toggleMic:(id)sender {
    (void)sender;
    if (self.view.recording) {
        [self stop:nil];
        return;
    }
    [NSUserDefaults.standardUserDefaults setBool:NO forKey:@"MicrophonePaused"];
    AVAuthorizationStatus status=[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    if (status==AVAuthorizationStatusNotDetermined) {
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if ([NSUserDefaults.standardUserDefaults boolForKey:@"MicrophonePaused"]) return;
                if (granted) dispatchAction(2,NULL);
                else self.feedback.stringValue=@"Allow Microphone in System Settings to talk to me.";
            });
        }];
    } else if (status==AVAuthorizationStatusAuthorized) dispatchAction(2,NULL);
    else self.feedback.stringValue=@"Allow Microphone in System Settings to talk to me.";
}
- (void)stop:(id)sender {
    (void)sender;
    [NSUserDefaults.standardUserDefaults setBool:YES forKey:@"MicrophonePaused"];
    dispatchAction(3,NULL);
    self.replyText = @"Microphone off. Press play to resume.";
    self.replyUntil = NSProcessInfo.processInfo.systemUptime + 5;
}
- (void)showPanel:(id)sender { (void)sender; [self.panel orderFrontRegardless]; }
- (void)layoutControls {
    BOOL detail=self.taskActive || self.voiceError || self.replyUntil>NSProcessInfo.processInfo.systemUptime;
    CGFloat height=(detail?132:48)+(self.expanded?50:0);
    CGFloat width=(detail || self.expanded)?300:48;
    NSRect box=self.panel.frame;
    if (fabs(box.size.height-height)>0.1 || fabs(box.size.width-width)>0.1) {
        box.origin.x+= (box.size.width-width)/2;
        box.size.width=width;
        box.origin.y+=box.size.height-height;
        box.size.height=height;
        [self.panel setFrame:box display:YES];
    }
    self.detailGlass.hidden=!detail;
    self.detailGlass.frame=NSMakeRect(22,self.expanded?53:3,256,82);
    self.inputGlass.hidden=!self.expanded;
    self.tray.button.toolTip=[NSString stringWithFormat:@"%@ · %@",self.activeConnection?:@"Anya",self.view.recording?@"Microphone on":@"Microphone paused"];
    self.view.toolTip=self.view.recording?@"Anya is listening. Double-click to type.":@"Listening is paused. Use the Anya menu to resume.";
}
- (void)toggleInput:(id)sender {
    (void)sender;
    self.expanded=!self.expanded;
    [self layoutControls];
    if (self.expanded) {
        [self.panel makeKeyAndOrderFront:nil];
        [self.panel makeFirstResponder:self.input];
    } else [self.panel resignKeyWindow];
}
- (void)submit:(id)sender {
    (void)sender;
    NSString *text = [self.input.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!text.length) return;
    [self.panel resignKeyWindow];
    self.input.stringValue = @"";
    if (self.expanded) [self toggleInput:nil];
    dispatchAction(1,text.UTF8String);
}
- (void)permissions:(id)sender {
    NSButton *button = sender;
    BOOL accessibility = button.tag == 1;
    // Request access from this running copy. A Settings link alone can leave
    // an older build listed and never register the current process.
    if (accessibility && !AXIsProcessTrusted()) {
        NSDictionary *options = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt: @YES};
        AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options);
    } else if (!accessibility && !CGPreflightScreenCaptureAccess()) {
        if (CGRequestScreenCaptureAccess()) return;
    }
    NSString *anchor = accessibility ? @"Privacy_Accessibility" : @"Privacy_ScreenCapture";
    NSURL *url = [NSURL URLWithString:[@"x-apple.systempreferences:com.apple.preference.security?" stringByAppendingString:anchor]];
    [[NSWorkspace sharedWorkspace] openURL:url];
}

- (void)explainAccess:(id)sender {
    (void)sender;
    NSURL *bundle = NSBundle.mainBundle.bundleURL;
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"Already enabled in System Settings?";
    alert.informativeText = [NSString stringWithFormat:
        @"Relaunch Anya first. If access is still off, macOS may have saved permission for another build. In Privacy & Security, remove the old Anya entry for each affected permission, then use + to add this copy and enable it.\n\n%@", bundle.path];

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
    [alert addButtonWithTitle:@"Show in Finder"];
    [alert addButtonWithTitle:@"Close"];
    [alert beginSheetModalForWindow:self.settings completionHandler:^(NSModalResponse response) {
        if (response == NSAlertFirstButtonReturn)
            [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[bundle]];
    }];
}

- (void)relaunchAnya:(id)sender {
    self.relaunch = YES;
    [self quit:sender];
}

- (NSString *)connectionJSON {
    NSData *data=[NSJSONSerialization dataWithJSONObject:@{
        @"provider":self.provider.selectedItem.representedObject?:@"codex",
        @"model":self.model.stringValue?:@"",@"endpoint":self.endpoint.stringValue?:@"",
        @"key":self.apiKey.stringValue?:@"",@"vision":@(self.visionInput.state==NSControlStateValueOn),
        @"request":@(self.connectionRequest)} options:0 error:nil];
    return [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
}
- (void)installLocal:(id)sender { (void)sender; dispatchAction(17,NULL); }
- (void)localMode:(id)sender { (void)sender; dispatchAction(15,NULL); self.connectionStatus.stringValue=@"Offline mode selected. All model processing stays on this Mac."; }
- (void)onlineMode:(id)sender { (void)sender; dispatchAction(16,NULL); self.connectionStatus.stringValue=@"Online mode selected. ChatGPT uses your existing sign-in."; }
- (void)save:(id)sender {
    (void)sender; self.connectionRequest++;
    self.connectionStatus.stringValue=@"Saving…";
    dispatchAction(11,self.connectionJSON.UTF8String);
}
- (void)refresh:(id)sender {
    (void)sender; self.connectionRequest++;
    self.connectionStatus.stringValue=@"Finding models on this server…";
    dispatchAction(14,self.connectionJSON.UTF8String);
}
- (void)test:(id)sender {
    (void)sender; self.connectionRequest++;
    self.connectionStatus.stringValue=@"Waiting for the selected model to reply…";
    dispatchAction(13,self.connectionJSON.UTF8String);
}
- (void)updateConnectionControls {
    NSString *provider=self.provider.selectedItem.representedObject;
    BOOL cli=[@[@"codex",@"claude",@"antigravity",@"opencode",@"cursor",@"kiro",@"pi",@"grok"] containsObject:provider];
    BOOL compatible=!cli && ![@[@"anthropic-byok",@"gemini-byok"] containsObject:provider];
    BOOL offline=[provider isEqual:@"offline"];
    self.model.enabled=!offline; self.endpoint.enabled=compatible&&!offline; self.apiKey.enabled=!cli&&!offline;
    self.refreshModels.enabled=compatible&&!offline; self.testConnection.enabled=YES;
    self.visionInput.enabled=compatible&&!offline;
}
- (void)chooseProvider:(id)sender {
    (void)sender; self.connectionRequest++;
    NSString *provider=self.provider.selectedItem.representedObject;
    NSDictionary *endpoints=@{
        @"offline":@"http://127.0.0.1:11434/v1",@"ollama":@"http://127.0.0.1:11434/v1",@"lmstudio":@"http://127.0.0.1:1234/v1",
        @"llamacpp":@"http://127.0.0.1:8080/v1",@"mlx":@"http://127.0.0.1:8080/v1",@"jan":@"http://127.0.0.1:1337/v1",
        @"openai-byok":@"https://api.openai.com/v1",@"openrouter":@"https://openrouter.ai/api/v1",
        @"groq":@"https://api.groq.com/openai/v1",@"deepseek":@"https://api.deepseek.com/v1",
        @"mistral":@"https://api.mistral.ai/v1",@"together":@"https://api.together.xyz/v1",@"xai":@"https://api.x.ai/v1"};
    NSDictionary *defaults=@{@"codex":@"gpt-6.1-sol",@"claude":@"claude-sonnet-5-6",
        @"antigravity":@"gemini-helium",@"opencode":@"opencode/big-pickle",@"cursor":@"auto",
        @"kiro":@"auto",@"pi":@"default",@"grok":@"grok-4.7",
        @"offline":@"anya-local",@"anthropic-byok":@"claude-sonnet-5-6",@"gemini-byok":@"gemini-2.5-flash"};
    self.model.stringValue=defaults[provider]?:@"";
    [self.model removeAllItems];
    if (defaults[provider]) [self.model addItemWithObjectValue:defaults[provider]];
    self.endpoint.stringValue=endpoints[provider]?:@"";
    self.apiKey.stringValue=@"";
    BOOL local=[@[@"offline",@"ollama",@"lmstudio",@"llamacpp",@"mlx",@"jan"] containsObject:provider];
    self.visionInput.state=NSControlStateValueOff;
    self.connectionStatus.stringValue=local?@"No API key needed on this Mac. Start the server, then refresh.":@"Enter credentials, refresh models, test, then save.";
    [self updateConnectionControls];
    if (local && ![provider isEqual:@"offline"]) [self refresh:nil];
    if ([provider isEqual:@"offline"]) [self localMode:nil];
    if ([@[@"codex",@"claude",@"antigravity",@"opencode",@"cursor",@"kiro",@"pi",@"grok"] containsObject:provider]) [self save:nil];
}
- (void)voiceChanged:(id)sender {
    (void)sender;
    NSString *voice=self.voiceChoice.selectedItem.representedObject ?: @"anya_kawaii";
    NSData *json=[NSJSONSerialization dataWithJSONObject:@{@"voice":voice,
        @"speed":@(self.voiceSpeed.doubleValue),@"interruptible":@(self.interruptible.state==NSControlStateValueOn)}
        options:0 error:nil];
    dispatchAction(9,[[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}
- (void)installVoice:(id)sender { (void)sender; dispatchAction(12,NULL); }
- (void)previewVoice:(id)sender { [self voiceChanged:sender]; dispatchAction(8,NULL); }
- (NSTextField *)label:(NSString *)text at:(NSRect)frame bold:(BOOL)bold {
    NSTextField *label=[NSTextField labelWithString:text];
    label.frame=frame; label.font=Typeface(bold?@"AtkinsonHyperlegible-Bold":@"AtkinsonHyperlegible-Regular",bold?19:13);
    [self.settings.contentView addSubview:label]; return label;
}
- (void)speed:(NSSlider *)slider { dispatchAction(5,slider.stringValue.UTF8String); }
- (void)showTrace:(id)sender { (void)sender; dispatchAction(6,NULL); }
- (void)quit:(id)sender { (void)sender; dispatchAction(3,NULL); [NSApp stop:nil]; }

- (void)showSettings:(id)sender {
    (void)sender;
    if (!self.settings) {
        self.settings=[[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,520,710)
            styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable backing:NSBackingStoreBuffered defer:NO];
        self.settings.releasedWhenClosed=NO; self.settings.title=@"Anya · Settings"; [self.settings center];
        NSView *content=self.settings.contentView;
        [self label:@"A voice for Anya" at:NSMakeRect(24,656,472,30) bold:YES];
        [self label:@"Whisper listens locally. Kokoro speaks locally." at:NSMakeRect(24,629,472,22) bold:NO];
        self.voiceChoice=[[NSPopUpButton alloc] initWithFrame:NSMakeRect(24,589,210,29) pullsDown:NO];
        for (NSArray *entry in @[@[@"Kawaii · Anya",@"anya_kawaii"],
                                 @[@"Sweet · Heart",@"af_heart"],@[@"Soft · Bella",@"af_bella"],
                                 @[@"Bright · Sky",@"af_sky"],@[@"Gentle · Nicole",@"af_nicole"]]) {
            [self.voiceChoice addItemWithTitle:entry[0]];
            self.voiceChoice.lastItem.representedObject=entry[1];
        }
        self.voiceChoice.target=self; self.voiceChoice.action=@selector(voiceChanged:);
        [content addSubview:self.voiceChoice];
        [content addSubview:[self button:@"Hear Anya" action:@selector(previewVoice:) frame:NSMakeRect(246,587,108,32)]];
        self.voiceSpeed=[NSSlider sliderWithValue:1.05 minValue:0.8 maxValue:1.25 target:self action:@selector(voiceChanged:)];
        self.voiceSpeed.frame=NSMakeRect(365,589,130,26);
        [self.voiceSpeed setAccessibilityLabel:@"Voice speed"];
        [content addSubview:self.voiceSpeed];
        self.interruptible=[NSButton checkboxWithTitle:@"Interrupt spoken replies with your voice · headphones" target:self action:@selector(voiceChanged:)];
        self.interruptible.frame=NSMakeRect(24,551,472,24); [content addSubview:self.interruptible];
        [content addSubview:[self button:@"Set up local speech" action:@selector(installVoice:) frame:NSMakeRect(310,517,186,28)]];
        [self label:@"Models & connections" at:NSMakeRect(24,504,472,30) bold:YES];
        self.provider=[[NSPopUpButton alloc] initWithFrame:NSMakeRect(24,465,211,30) pullsDown:NO];
        for (NSArray *entry in @[@[@"ChatGPT · Codex",@"codex"],@[@"Claude Code",@"claude"],@[@"Antigravity",@"antigravity"],
             @[@"OpenCode",@"opencode"],@[@"Cursor",@"cursor"],@[@"Kiro",@"kiro"],@[@"Pi",@"pi"],@[@"Grok",@"grok"],
             @[@"OpenAI-compatible API",@"openai-byok"],@[@"Local mode · Offline",@"offline"],@[@"Local · Ollama",@"ollama"],
             @[@"Local · LM Studio",@"lmstudio"],@[@"Local · llama.cpp",@"llamacpp"],
             @[@"Local · MLX",@"mlx"],@[@"Local · Jan",@"jan"],
             @[@"OpenRouter",@"openrouter"],@[@"Groq",@"groq"],@[@"DeepSeek",@"deepseek"],
             @[@"Mistral",@"mistral"],@[@"Together AI",@"together"],@[@"xAI",@"xai"],@[@"Anthropic API",@"anthropic-byok"],@[@"Gemini API",@"gemini-byok"]]) {
            [self.provider addItemWithTitle:entry[0]]; self.provider.lastItem.representedObject=entry[1];
        }
        self.provider.target=self; self.provider.action=@selector(chooseProvider:); [content addSubview:self.provider];
        self.model=[[NSComboBox alloc] initWithFrame:NSMakeRect(247,465,249,29)];
        [self.model addItemsWithObjectValues:@[@"gpt-6.1-sol",@"claude-sonnet-5-6",@"gemini-helium",
            @"opencode/big-pickle",@"opencode/glm-5.3-flash-free",@"auto",@"qwen3:4b"]];
        self.model.placeholderString=@"Model ID · custom IDs welcome"; [content addSubview:self.model];
        self.endpoint=[[NSTextField alloc] initWithFrame:NSMakeRect(24,427,472,28)];
        self.endpoint.placeholderString=@"OpenAI-compatible endpoint · https://…/v1";
        [content addSubview:self.endpoint];
        self.apiKey=[[NSSecureTextField alloc] initWithFrame:NSMakeRect(24,389,343,28)];
        self.apiKey.placeholderString=@"API key · optional for local servers"; [content addSubview:self.apiKey];
        [content addSubview:[self button:@"Save connection" action:@selector(save:) frame:NSMakeRect(374,387,123,32)]];
        self.visionInput=[NSButton checkboxWithTitle:@"Use image input · leave off for text models (local OCR)" target:nil action:nil];
        self.visionInput.frame=NSMakeRect(24,354,472,24); [content addSubview:self.visionInput];
        self.refreshModels=[self button:@"Refresh models" action:@selector(refresh:) frame:NSMakeRect(24,315,140,30)];
        self.testConnection=[self button:@"Test model" action:@selector(test:) frame:NSMakeRect(174,315,122,30)];
        [content addSubview:self.refreshModels]; [content addSubview:self.testConnection];
        [content addSubview:[self button:@"Set up offline" action:@selector(installLocal:) frame:NSMakeRect(308,315,188,30)]];
        self.connectionStatus=[self label:@"Choose a connection to get started." at:NSMakeRect(24,277,472,32) bold:NO];
        self.connectionStatus.lineBreakMode=NSLineBreakByTruncatingTail;
        [self label:@"Text models read controls and OCR. CLI providers use their existing sign-in." at:NSMakeRect(24,246,472,26) bold:NO];
        [self label:@"Desktop access" at:NSMakeRect(24,207,260,30) bold:YES];
        self.accessHelp=[self button:@"Already enabled?" action:@selector(explainAccess:) frame:NSMakeRect(326,207,170,30)];
        [content addSubview:self.accessHelp];
        self.permissionStatus=[self label:@"" at:NSMakeRect(24,181,472,22) bold:NO];
        NSButton *ax=[self button:@"Accessibility…" action:@selector(permissions:) frame:NSMakeRect(24,143,145,31)];
        ax.tag=1; [content addSubview:ax];
        [content addSubview:[self button:@"Screen Recording…" action:@selector(permissions:) frame:NSMakeRect(178,143,165,31)]];
        self.relaunchButton=[self button:@"Relaunch Anya" action:@selector(relaunchAnya:) frame:NSMakeRect(352,143,144,31)];
        [content addSubview:self.relaunchButton];
        [self label:@"Cursor glide" at:NSMakeRect(24,102,120,24) bold:NO];
        NSSlider *speed=[NSSlider sliderWithValue:180 minValue:35 maxValue:450 target:self action:@selector(speed:)];
        speed.frame=NSMakeRect(148,104,345,24); [speed setAccessibilityLabel:@"Mouse glide duration"];
        speed.continuous=NO; self.glide=speed; [content addSubview:speed];
        self.message=[self label:@"" at:NSMakeRect(24,59,472,25) bold:NO];
        self.message.lineBreakMode=NSLineBreakByTruncatingTail;
        [content addSubview:[self button:@"Task trace" action:@selector(showTrace:) frame:NSMakeRect(24,18,108,30)]];
        [content addSubview:[self button:@"Local · Offline" action:@selector(localMode:) frame:NSMakeRect(148,18,155,30)]];
        [content addSubview:[self button:@"Online · ChatGPT" action:@selector(onlineMode:) frame:NSMakeRect(310,18,186,30)]];
        NSString *preferences=[NSHomeDirectory() stringByAppendingPathComponent:@"Library/Application Support/Anya/voice/preferences.json"];
        NSData *saved=[NSData dataWithContentsOfFile:preferences];
        NSDictionary *voice=saved ? [NSJSONSerialization JSONObjectWithData:saved options:0 error:nil] : nil;
        if (voice) {
            NSString *selected = voice[@"voice"] ?: @"af_heart";
            if ([selected isEqual:@"af_heart"] && (!voice[@"kawaii"] || [voice[@"kawaii"] boolValue]))
                selected = @"anya_kawaii";
            for (NSMenuItem *item in self.voiceChoice.itemArray)
                if ([item.representedObject isEqual:selected]) { [self.voiceChoice selectItem:item]; break; }
            if (voice[@"speed"]) self.voiceSpeed.doubleValue=[voice[@"speed"] doubleValue];
            self.interruptible.state=[voice[@"interruptible"] boolValue] ? NSControlStateValueOn : NSControlStateValueOff;
        }
        dispatchAction(7,NULL);
        [self updateConnectionControls];
    }
    [NSApp activate]; [self.settings makeKeyAndOrderFront:nil];
}

@end

static PanelController *controller;

bool registration_run(Action action, const char *product) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        dispatchAction = action;
        controller = [PanelController new];
        controller.product = @(product);
        [controller start];
        [NSApp run];
        if (controller.shortcut) UnregisterEventHotKey(controller.shortcut);
        if (controller.shortcutHandler) RemoveEventHandler(controller.shortcutHandler);
        if (controller.escapeMonitor) [NSEvent removeMonitor:controller.escapeMonitor];
        BOOL relaunch = controller.relaunch;
        controller = nil;
        return relaunch;
    }
}

void registration_state(const char *label, const char *note, double amplitude, bool recording, uint64_t seconds, int permission) {
    @autoreleasepool {
        NSString *state = @(label), *message = @(note);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!controller) return;
            BOOL redraw = recording || [state isEqual:@"Speaking"] ||
                controller.view.recording != recording || ![controller.view.status isEqual:state];
            controller.view.status = state;
            controller.view.toolTip = message;
            [controller.view setAccessibilityLabel:[state stringByAppendingFormat:@" · %@",message]];
            controller.view.amplitude = amplitude;
            controller.view.recording = recording;
            if (redraw) controller.view.needsDisplay = YES;
            controller.taskActive=[@[@"Working",@"Thinking",@"Paused for you"] containsObject:state] || [state hasPrefix:@"Review"];
            BOOL canStop = recording || controller.taskActive || [state isEqual:@"Speaking"];
            SEL action = canStop ? @selector(stop:) : @selector(toggleMic:);
            if (controller.mic.action != action || !controller.mic.toolTip) {
                NSString *hint = canStop ? @"Stop task, speech and microphone" : @"Resume listening";
                controller.mic.image=[NSImage imageWithSystemSymbolName:canStop?@"stop.circle.fill":@"play.circle.fill"
                    accessibilityDescription:hint];
                controller.mic.toolTip = hint;
                controller.mic.action = action;
            }
            controller.voiceError=[message containsString:@"Allow "] || [message localizedCaseInsensitiveContainsString:@"error"] || [message localizedCaseInsensitiveContainsString:@"failed"] || [message containsString:@"timed out"] || [message hasPrefix:@"Microphone"] || [message hasPrefix:@"Voice:"] || [message hasPrefix:@"Install local"];
            if (controller.voiceError) {
                controller.replyUntil = 0;
            } else if ([state isEqual:@"Speaking"] && ![NSUserDefaults.standardUserDefaults boolForKey:@"MicrophonePaused"]) {
                controller.replyUntil=NSProcessInfo.processInfo.systemUptime+8;
                controller.replyText=message;
            }
            BOOL reply=!controller.taskActive && !controller.voiceError && controller.replyUntil>NSProcessInfo.processInfo.systemUptime;
            controller.statusLabel.stringValue=reply?@"Anya":state;

            controller.statusLabel.toolTip=controller.activeConnection;
            controller.feedback.stringValue=reply?(controller.replyText?:message):message;
            if ([state isEqual:@"Thinking"]) controller.feedback.stringValue=[NSString stringWithFormat:@"Waiting for %@…",controller.activeConnection?:@"model"];
            controller.feedback.toolTip=controller.feedback.stringValue;
            [controller layoutControls];
            controller.usage.stringValue = [NSString stringWithFormat:@"%llu:%02llu",seconds/60,seconds%60];
            controller.message.stringValue = message;
            controller.accessHelp.hidden = permission == 3;
            controller.relaunchButton.hidden = permission == 3;
            controller.relaunchButton.enabled = !controller.taskActive;
            controller.permissionStatus.stringValue = permission == 3
                ? @"Desktop access is ready. You can close Settings."
                : [NSString stringWithFormat:@"Accessibility %@   ·   Screen Recording %@",
                    permission & 1 ? @"on" : @"off", permission & 2 ? @"on" : @"off"];
        });
    }
}

void registration_profile(const char *provider, const char *model) {
    @autoreleasepool {
        NSString *p = @(provider), *m = @(model);
        dispatch_async(dispatch_get_main_queue(), ^{
            for (NSMenuItem *item in controller.provider.itemArray) {
                if ([item.representedObject isEqual:p]) { [controller.provider selectItem:item]; break; }
            }
            controller.model.stringValue = m;
        });
    }
}

void registration_trace(const char *text) {
    @autoreleasepool {
        NSString *markdown = @(text);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!controller) return;
            if (!controller.trace) {
                controller.trace = [[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,620,450)
                    styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskResizable
                    backing:NSBackingStoreBuffered defer:NO];
                controller.trace.releasedWhenClosed = NO;
                [controller.trace center];
                controller.trace.title = @"Task trace";
                NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:controller.trace.contentView.bounds];
                scroll.autoresizingMask = NSViewWidthSizable|NSViewHeightSizable;
                scroll.hasVerticalScroller = YES;
                controller.traceText = [[NSTextView alloc] initWithFrame:scroll.bounds];
                controller.traceText.editable = NO;
                controller.traceText.font = Typeface(@"IBMPlexMono-Regular",12);
                controller.traceText.textContainerInset = NSMakeSize(20,20);
                scroll.documentView = controller.traceText;
                [controller.trace.contentView addSubview:scroll];
            }
            controller.traceText.string = markdown;
            [NSApp activate];
            [controller.trace makeKeyAndOrderFront:nil];
        });
    }
}

void registration_connection(const char *text) {
    @autoreleasepool {
        NSData *data=[@(text) dataUsingEncoding:NSUTF8StringEncoding];
        NSDictionary *profile=[NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        dispatch_async(dispatch_get_main_queue(), ^{
            for (NSMenuItem *item in controller.provider.itemArray)
                if ([item.representedObject isEqual:profile[@"provider"]]) { [controller.provider selectItem:item]; break; }
            controller.glide.doubleValue=[profile[@"glide"] doubleValue];
            controller.model.stringValue=profile[@"model"]?:@"";
            controller.endpoint.stringValue=profile[@"endpoint"]?:@"";
            controller.apiKey.stringValue=profile[@"key"]?:@"";
            controller.visionInput.state=[profile[@"vision"] boolValue]?NSControlStateValueOn:NSControlStateValueOff;
            [controller updateConnectionControls];
        });
    }
}
void registration_models(const char *text) {
    @autoreleasepool {
        NSData *data=[@(text) dataUsingEncoding:NSUTF8StringEncoding];
        NSDictionary *result=[NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
        dispatch_async(dispatch_get_main_queue(), ^{
            if ([result[@"request"] unsignedIntegerValue]!=controller.connectionRequest) return;
            if (result[@"models"]) {
                NSString *selected=controller.model.stringValue;
                [controller.model removeAllItems];
                for (NSDictionary *model in result[@"models"]) [controller.model addItemWithObjectValue:model[@"id"]];
                if (!selected.length && controller.model.numberOfItems) selected=[controller.model itemObjectValueAtIndex:0];
                // Prefer an actually local Ollama model over cloud aliases when no model was selected.
                if (!controller.model.stringValue.length && [controller.provider.selectedItem.representedObject isEqual:@"ollama"])
                    for (NSDictionary *model in result[@"models"])
                        if (![model[@"id"] containsString:@"cloud"]) { selected=model[@"id"]; break; }
                controller.model.stringValue=selected?:@"";
            }
            controller.connectionStatus.stringValue=result[@"message"]?:@"";
            controller.connectionStatus.toolTip=controller.connectionStatus.stringValue;
        });
    }
}

void registration_active(const char *text) { @autoreleasepool {NSString *value=@(text);dispatch_async(dispatch_get_main_queue(), ^{controller.activeConnection=value;controller.panel.title=[@"Anya · " stringByAppendingString:value];});} }

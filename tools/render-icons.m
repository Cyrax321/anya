// Run via tools/render-icons from the project root.
#import "../native/AnyaAppearance.h"
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 4) return 2;
        int n = atoi(argv[1]);
        NSString *kind = @(argv[2]);
        NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL
            pixelsWide:n pixelsHigh:n bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO
            colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:0 bitsPerPixel:0];
        NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithBitmapImageRep:bitmap];
        NSRect box=NSMakeRect(0,0,n,n);
        if ([kind isEqualToString:@"tray"]) {
            AnyaDrawCompanion(box,0,0,NO,YES);
        } else {
            NSImage *portrait = [[NSImage alloc] initWithContentsOfFile:@"artwork/anya-portrait.png"];
            if (!portrait) return 1;
            if ([kind isEqualToString:@"icon"]) {
                CGFloat padding = round(n * 0.065);
                box = NSInsetRect(box, padding, padding);
                [[NSBezierPath bezierPathWithRoundedRect:box xRadius:n*0.2 yRadius:n*0.2] addClip];
            }
            NSGraphicsContext.currentContext.imageInterpolation = NSImageInterpolationHigh;
            [portrait drawInRect:box fromRect:NSZeroRect operation:NSCompositingOperationSourceOver fraction:1];
        }
        NSData *png=[bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        return [png writeToFile:@(argv[3]) atomically:YES] ? 0 : 1;
    }
}

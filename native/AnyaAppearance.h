#import <AppKit/AppKit.h>

// Shared vector artwork for the floating control and desktop pointer.
static inline NSBezierPath *AnyaPointer(NSRect box) {
    NSBezierPath *path = [NSBezierPath bezierPath];
    NSPoint (^p)(CGFloat,CGFloat) = ^NSPoint(CGFloat x,CGFloat y) {
        return NSMakePoint(box.origin.x+x*box.size.width,box.origin.y+y*box.size.height);
    };
    [path moveToPoint:p(0.07,0.82)];
    [path curveToPoint:p(0.25,0.98) controlPoint1:p(0.03,0.95) controlPoint2:p(0.12,1.03)];
    [path lineToPoint:p(0.86,0.77)];
    [path curveToPoint:p(0.87,0.47) controlPoint1:p(1.04,0.71) controlPoint2:p(1.03,0.53)];
    [path lineToPoint:p(0.60,0.38)];
    [path lineToPoint:p(0.50,0.11)];
    [path curveToPoint:p(0.21,0.12) controlPoint1:p(0.45,-0.04) controlPoint2:p(0.26,-0.04)];
    [path closePath];
    return path;
}
static inline void AnyaDrawPointer(NSRect box, BOOL outlined) {
    NSBezierPath *path = AnyaPointer(box);
    if (outlined) {
        [NSGraphicsContext saveGraphicsState];
        NSShadow *glow = [NSShadow new];
        glow.shadowColor = [NSColor colorWithSRGBRed:0.45 green:0.91 blue:1 alpha:0.8];
        glow.shadowBlurRadius = 7;
        [glow set];
        [NSColor.whiteColor setStroke];
        path.lineWidth = 5;
        [path stroke];
        [NSGraphicsContext restoreGraphicsState];
    }
    [[[NSGradient alloc] initWithStartingColor:[NSColor colorWithSRGBRed:0.07 green:0.15 blue:0.18 alpha:1]
        endingColor:[NSColor colorWithSRGBRed:0.14 green:0.19 blue:0.22 alpha:1]] drawInBezierPath:path angle:80];
    [[NSColor colorWithWhite:outlined?1:0.19 alpha:outlined?0.95:0.65] setStroke];
    path.lineWidth = outlined ? 3.5 : 1;
    [path stroke];
}

// The menu silhouette, app artwork and animated control share a 100-point grid.
static inline NSColor *AnyaColor(unsigned rgb) {
    return [NSColor colorWithSRGBRed:((rgb >> 16) & 255)/255.0
                              green:((rgb >> 8) & 255)/255.0 blue:(rgb & 255)/255.0 alpha:1];
}
// Original chibi portrait. Paths use a 100-point, top-left coordinate system.
static inline NSBezierPath *AnyaShape(const char *commands, unsigned color, CGFloat outline) {
    NSBezierPath *path = [NSBezierPath bezierPath];
    while (*commands) {
        char command=*commands++;
        if (command == 'Z') { [path closePath]; continue; }
        if (command!='M' && command!='L' && command!='C') continue;
        double v[6];
        for (int i=0;i<(command=='C'?6:2);i++) {
            char *end;
            v[i]=strtod(commands,&end);
            commands=end;
        }
        if (command=='M') [path moveToPoint:NSMakePoint(v[0],v[1])];
        if (command=='L') [path lineToPoint:NSMakePoint(v[0],v[1])];
        if (command=='C') [path curveToPoint:NSMakePoint(v[4],v[5])
            controlPoint1:NSMakePoint(v[0],v[1]) controlPoint2:NSMakePoint(v[2],v[3])];
    }
    [AnyaColor(color) setFill]; [path fill];
    if (outline>0) {
        [AnyaColor(0x291d48) setStroke]; path.lineWidth=outline;
        path.lineJoinStyle=NSLineJoinStyleRound; path.lineCapStyle=NSLineCapStyleRound; [path stroke];
    }
    return path;
}
static inline void AnyaOval(double x,double y,double w,double h,unsigned color) {
    [AnyaColor(color) setFill];
    [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x-w/2,y-h/2,w,h)] fill];
}
static inline void AnyaDrawCompanion(NSRect box, double time, CGFloat energy, BOOL muted, BOOL tray) {
    [NSGraphicsContext saveGraphicsState];
    NSAffineTransform *t=[NSAffineTransform transform];
    [t translateXBy:NSMidX(box) yBy:NSMidY(box)];
    [t scaleXBy:box.size.width/100 yBy:-box.size.height/100];
    [t rotateByDegrees:1.6*sin(time*1.6)];
    [t translateXBy:-50 yBy:-50+sin(time*2)*1.2-energy];
    [t concat];
    const unsigned ink=0x291d48;
    const char *hair="M12 52 C6 30 22 10 45 10 C38 4 32 5 30 7 C36 0 49 1 54 10 C86 9 99 40 88 65 C88 74 91 77 95 79 C91 83 86 84 82 83 L85 89 C69 93 31 93 15 89 L18 83 C11 84 7 81 5 79 C13 75 12 62 12 52Z";
    if (tray) {
        AnyaShape(hair,0,0);
        for (int x=28;x<80;x+=32) NSRectFillUsingOperation(NSMakeRect(x,47,13,23),NSCompositingOperationClear);
        [NSGraphicsContext restoreGraphicsState]; return;
    }
    NSBezierPath *back=AnyaShape(hair,ink,0);
    [NSColor.whiteColor setStroke]; back.lineWidth=6; back.lineJoinStyle=NSLineJoinStyleRound; [back stroke];
    AnyaShape(hair,0x54418b,2.8);
    AnyaShape("M32 82 L50 88 L68 82 L66 97 L50 92 L34 97Z",0x57d7dc,2);
    AnyaShape("M16 49 C18 21 80 14 84 51 C94 93 9 99 16 49Z",0xffdfce,2.4);
    AnyaShape("M20 54 C43 55 56 40 56 40 L74 51 L80 48 L73 29 L28 32Z",0xffb6ac,0);
    for(int side=0;side<2;side++) {
        [NSGraphicsContext saveGraphicsState];
        if(side){ NSAffineTransform *f=[NSAffineTransform transform]; [f translateXBy:100 yBy:0]; [f scaleXBy:-1 yBy:1]; [f concat]; }
        AnyaOval(28,68,12,5,0xff93a1);
        AnyaShape("M24 67 L23 69 M28 67 L27 69 M32 67 L31 69",0xf87994,0);
        if (muted || fmod(time,4.9)>4.68) {
            AnyaShape("M25 60 C29 54 39 54 43 61 C36 59 32 59 25 60Z",ink,1);
        } else {
            AnyaOval(34.5,58,16,18,0xfffcf3);
            AnyaOval(35,57,13.8,18,ink);
            AnyaOval(35,60,11.8,10,0x7161ed);
            AnyaOval(35,62.7,9,4.4,0x63ecfa);
            AnyaOval(35,56,6,10,ink);
            AnyaShape("M43 54 C41 47 33 45 27 49 L22 47 L25 52 L22 51 L26 56 C30 49 38 49 43 54Z",ink,1);
            AnyaOval(side?38:32,53,5.2,5.2,0xffffff);
            AnyaOval(side?32:38,60,2.4,2.4,0xffffff);
        }
        [NSGraphicsContext restoreGraphicsState];
    }
    AnyaShape("M46 70 C49 72 52 72 55 70 C53 76 48 76 46 70Z",0xf67786,1.45);
    if (energy>0.12) AnyaOval(50.5,72,7,4+energy*6,0xb34064);
    AnyaShape("M14 47 C13 23 34 9 54 13 C78 15 92 32 85 55 L87 78 C81 75 77 67 77 53 C67 50 59 41 57 34 C55 41 47 46 40 47 L43 40 C36 46 30 49 23 50 C24 65 21 72 14 78 C18 65 11 59 14 47Z",0xb3a0ff,2.1);
    AnyaShape("M15 46 C16 19 45 10 63 18 C40 15 25 28 20 45 L19 65Z",0xe1d6ff,0);
    AnyaShape("M23 38 C31 24 44 22 53 22 L48 26 L54 26 C46 26 36 28 33 33 L33 29Z",0xffeeff,0);
    AnyaShape("M34 38 L37 32 L37 36 L42 34 L38 38Z",0xffeeff,0);
    AnyaShape("M62 23 C75 27 82 35 82 47 C78 39 75 37 72 35 L74 40Z",0x8973de,0);
    AnyaShape("M12 45 L24 37 L25 41 L14 49Z",0xf58ba6,1.4);
    AnyaShape("M14 38 L22 46 L19 49 L11 41Z",0xffcc84,1.4);
    AnyaShape("M73 40 C73 24 84 25 94 14 C97 22 91 28 88 30 L95 27 C95 33 90 37 84 38 L88 39 C86 44 79 45 73 40Z",0xfffaff,2.3);
    AnyaShape("M73 29 L77 36 L85 39 L77 42 L73 50 L69 42 L61 39 L69 36Z",0xffc548,2);
    AnyaOval(72,38,4,4,0xfff9db);
    [NSGraphicsContext restoreGraphicsState];
}

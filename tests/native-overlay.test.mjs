import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test("macOS native regressions keep fullscreen bar fallback, guarded double-click undo, and nil-safe font attrs", () => {
  const recording = readFileSync("src-tauri/native/macos/Recording.m", "utf8");
  const overlay = readFileSync("src-tauri/native/macos/Overlay.m", "utf8");
  const pin = readFileSync("src-tauri/native/macos/PinPanel.m", "utf8");
  if (!/CGFloat x0 = round\(NSMidX\(work\) - w \/ 2\.0\)[\s\S]*return CGRectMake\(x0, y0/.test(recording))
    throw new Error("barFrame fullscreen fallback missing");
  if (!/BOOL justPointTool = s\.activeTool == SNToolPen/.test(overlay))
    throw new Error("double-click annotation guard missing");
  for (const [name, src] of [["Overlay.m", overlay], ["PinPanel.m", pin], ["Recording.m", recording]]) {
    if (/@\{[\s\S]{0,80}NSFontAttributeName/.test(src))
      throw new Error(`${name} must use nil-safe SNTextAttrs instead of @{ NSFontAttributeName : ... }`);
    if (/monospacedSystemFontOfSize:/.test(src))
      throw new Error(`${name} must use SNMonoDigitFont/SNMonoFont helper instead of raw monospacedSystemFontOfSize:`);
  }
});

test("macOS window filtering, hover depth and Retina redaction", {
  skip: process.platform !== "darwin",
}, () => {
  const dir = mkdtempSync(join(tmpdir(), "sance-overlay-"));
  try {
    const binary = join(dir, "native-overlay");
    execFileSync("clang", [
      "-Wall", "-Wextra", "-Werror", "-fobjc-arc", "-fblocks", "-mmacosx-version-min=15.0",
      "tests/native-overlay.m", "-framework", "AppKit", "-framework", "ScreenCaptureKit",
      "-framework", "QuartzCore", "-framework", "CoreImage", "-framework", "ApplicationServices", "-o", binary,
    ]);
    execFileSync(binary, { stdio: "inherit", timeout: 15000 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("macOS SNConvertMp4ToGif transcodes multi-frame MP4 without ARC/pool crash", {
  skip: process.platform !== "darwin",
}, () => {
  const dir = mkdtempSync(join(tmpdir(), "sance-gif-conv-"));
  try {
    const harness = join(dir, "harness.m");
    writeFileSync(harness, `
#import "${process.cwd()}/src-tauri/native/macos/Recording.m"
#include <assert.h>
void SNEmit(uint64_t ctx, NSDictionary *event) { (void)ctx; (void)event; }
BOOL SNRecordingEnglish(void) { return YES; }
double sn_flip(double height, double y, double h) { return height - y - h; }

static void writeSyntheticMp4(NSURL *url) {
    NSError *err = nil;
    AVAssetWriter *writer = [[AVAssetWriter alloc] initWithURL:url fileType:AVFileTypeMPEG4 error:&err];
    assert(writer && !err);
    NSDictionary *settings = @{
        AVVideoCodecKey: AVVideoCodecTypeH264,
        AVVideoWidthKey: @128,
        AVVideoHeightKey: @96,
    };
    AVAssetWriterInput *input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
    AVAssetWriterInputPixelBufferAdaptor *adaptor = [AVAssetWriterInputPixelBufferAdaptor
        assetWriterInputPixelBufferAdaptorWithAssetWriterInput:input
        sourcePixelBufferAttributes:@{(id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)}];
    assert([writer canAddInput:input]);
    [writer addInput:input];
    assert([writer startWriting]);
    [writer startSessionAtSourceTime:kCMTimeZero];
    for (int i = 0; i < 450; i++) {
        while (!input.readyForMoreMediaData) usleep(1000);
        CVPixelBufferRef pb = NULL;
        assert(CVPixelBufferCreate(NULL, 128, 96, kCVPixelFormatType_32BGRA, NULL, &pb) == kCVReturnSuccess);
        CVPixelBufferLockBaseAddress(pb, 0);
        uint8_t *base = CVPixelBufferGetBaseAddress(pb);
        size_t bpr = CVPixelBufferGetBytesPerRow(pb);
        for (int y = 0; y < 96; y++) {
            uint8_t *row = base + y * bpr;
            for (int x = 0; x < 128; x++) {
                row[x * 4 + 0] = (uint8_t)((x + i * 30) & 255);
                row[x * 4 + 1] = (uint8_t)((y + i * 20) & 255);
                row[x * 4 + 2] = (uint8_t)(200 - i * 20);
                row[x * 4 + 3] = 255;
            }
        }
        CVPixelBufferUnlockBaseAddress(pb, 0);
        assert([adaptor appendPixelBuffer:pb withPresentationTime:CMTimeMake(i, 30)]);
        CVPixelBufferRelease(pb);
    }
    [writer endSessionAtSourceTime:CMTimeMake(450, 30)];
    [input markAsFinished];
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [writer finishWritingWithCompletionHandler:^{ dispatch_semaphore_signal(sem); }];
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC));
    assert(writer.status == AVAssetWriterStatusCompleted);
}

int main(void) {
    @autoreleasepool {
        NSString *dir = NSTemporaryDirectory();
        NSString *mp4 = [dir stringByAppendingPathComponent:@"sance-test-src.mp4"];
        NSString *gif = [dir stringByAppendingPathComponent:@"sance-test-out.gif"];
        [NSFileManager.defaultManager removeItemAtPath:mp4 error:nil];
        [NSFileManager.defaultManager removeItemAtPath:gif error:nil];
        writeSyntheticMp4([NSURL fileURLWithPath:mp4]);

        // Run off-main-thread on a background GCD queue (matches System.m dispatch).
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        NSTimeInterval start = NSProcessInfo.processInfo.systemUptime;
        __block id res = nil;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            @autoreleasepool {
                res = SNConvertMp4ToGif(@{
                    @"src": mp4,
                    @"dst": gif,
                    @"fps": @15,
                    @"seconds": @15,
                    @"side": @96,
                    @"bytes": @(32ULL * 1024 * 1024)
                });
            }
            dispatch_semaphore_signal(sem);
        });
        assert(dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC)) == 0);
        assert([res isKindOfClass:NSDictionary.class] && !res[@"error"]);
        assert([res[@"width"] intValue] == 96 && [res[@"height"] intValue] == 72);
        assert([res[@"duration_ms"] longLongValue] == 15000);
        printf("15s MP4 128x96 30fps -> GIF 96x72 15fps: %.3fs\\n", NSProcessInfo.processInfo.systemUptime - start);
        CGImageSourceRef frames = CGImageSourceCreateWithURL((__bridge CFURLRef)[NSURL fileURLWithPath:gif], NULL);
        assert(frames && CGImageSourceGetCount(frames) == 225);
        CFRelease(frames);
        NSString *b64 = res[@"thumb"];
        assert([b64 isKindOfClass:NSString.class] && b64.length > 20);
        NSData *thumb = [[NSData alloc] initWithBase64EncodedString:b64 options:0];
        assert(thumb.length > 8 && ((const uint8_t *)thumb.bytes)[0] == 0x89 && ((const uint8_t *)thumb.bytes)[1] == 'P');
        NSData *gifBytes = [NSData dataWithContentsOfFile:gif];
        assert(gifBytes.length > 100 &&
               (memcmp(gifBytes.bytes, "GIF89a", 6) == 0 || memcmp(gifBytes.bytes, "GIF87a", 6) == 0));
        [NSFileManager.defaultManager removeItemAtPath:mp4 error:nil];
        [NSFileManager.defaultManager removeItemAtPath:gif error:nil];
    }
    return 0;
}
`);
    const binary = join(dir, "gif-conv");
    execFileSync("clang", [
      "-Wall", "-Wextra", "-Werror", "-fobjc-arc", "-fblocks", "-mmacosx-version-min=15.0",
      harness, "-I", "src-tauri/native/macos",
      "-framework", "AppKit", "-framework", "AVFoundation", "-framework", "ScreenCaptureKit",
      "-framework", "CoreMedia", "-framework", "CoreVideo", "-framework", "VideoToolbox",
      "-framework", "ImageIO", "-framework", "UniformTypeIdentifiers",
      "-o", binary,
    ]);
    execFileSync(binary, { stdio: "inherit", timeout: 60000 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("macOS Apple Vision OCR accurately reads bilingual Chinese + English lines with monotonic stops", {
  skip: process.platform !== "darwin",
}, () => {
  const dir = mkdtempSync(join(tmpdir(), "sance-ocr-"));
  try {
    const harness = join(dir, "ocr-test.m");
    writeFileSync(harness, `
#import "${process.cwd()}/src-tauri/native/macos/Recognition.m"
#include <assert.h>
CGImageRef SNImage(NSDictionary *args, NSData *bytes) { (void)args; (void)bytes; return NULL; }
double sn_flip(double height, double y, double h) { return height - y - h; }

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        const int W = 900, H = 220;
        CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef cg = CGBitmapContextCreate(NULL, W, H, 8, W * 4, cs,
                                                kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
        CGColorSpaceRelease(cs);
        assert(cg);
        CGContextTranslateCTM(cg, 0, H);
        CGContextScaleCTM(cg, 1, -1);
        NSGraphicsContext *prev = NSGraphicsContext.currentContext;
        NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:cg flipped:YES];
        [[NSColor colorWithSRGBRed:0.07 green:0.08 blue:0.10 alpha:1.0] setFill];
        NSRectFill(NSMakeRect(0, 0, W, H));
        NSDictionary *attrs = @{
            NSFontAttributeName : [NSFont systemFontOfSize:26 weight:NSFontWeightRegular],
            NSForegroundColorAttributeName : NSColor.whiteColor,
        };
        [@"已更新仓库简介与 8 个 Topics" drawAtPoint:NSMakePoint(36, 40) withAttributes:attrs];
        [@"OpenAI https://openai.com 翻译此页" drawAtPoint:NSMakePoint(36, 124) withAttributes:attrs];
        NSGraphicsContext.currentContext = prev;

        CGImageRef img = CGBitmapContextCreateImage(cg);
        CGContextRelease(cg);
        assert(img);

        NSDictionary *res = SNRecognizeImage(img, nil);
        CGImageRelease(img);
        assert([res isKindOfClass:NSDictionary.class] && !res[@"error"]);
        NSString *text = res[@"text"];
        NSArray *blocks = res[@"blocks"];
        assert(text.length > 0 && blocks.count >= 2);
        assert([text containsString:@"已更新仓库简介"]);
        assert([text containsString:@"Topics"]);
        assert([text containsString:@"openai.com"]);
        assert([text containsString:@"翻译此页"]);

        NSInteger prevRow = -1;
        for (NSDictionary *blk in blocks) {
            NSString *line = blk[@"text"];
            NSArray<NSNumber *> *stops = blk[@"stops"];
            NSInteger row = [blk[@"row"] integerValue];
            assert(row >= prevRow);
            prevRow = row;
            assert(stops.count == line.length + 1);
            assert(stops.firstObject.doubleValue >= 0.0 && stops.firstObject.doubleValue <= 0.001);
            assert(stops.lastObject.doubleValue >= 0.999 && stops.lastObject.doubleValue <= 1.0);
            for (NSUInteger i = 1; i < stops.count; i++)
                assert(stops[i].doubleValue >= stops[i - 1].doubleValue);
        }
        printf("Vision OCR bilingual test passed: %s\\n", text.UTF8String);

        // Also test realistic 1x small 12pt dark-mode UI text (typical 1x monitor screenshot).
        const int SW = 560, SH = 120;
        CGColorSpaceRef cs2 = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef cg2 = CGBitmapContextCreate(NULL, SW, SH, 8, SW * 4, cs2,
                                                 kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
        CGColorSpaceRelease(cs2);
        assert(cg2);
        CGContextTranslateCTM(cg2, 0, SH);
        CGContextScaleCTM(cg2, 1, -1);
        NSGraphicsContext *prev2 = NSGraphicsContext.currentContext;
        NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:cg2 flipped:YES];
        [[NSColor colorWithSRGBRed:0.08 green:0.08 blue:0.09 alpha:1.0] setFill];
        NSRectFill(NSMakeRect(0, 0, SW, SH));
        NSDictionary *smallAttrs = @{
            NSFontAttributeName : [NSFont systemFontOfSize:13 weight:NSFontWeightRegular],
            NSForegroundColorAttributeName : [NSColor colorWithSRGBRed:0.86 green:0.87 blue:0.89 alpha:1.0],
        };
        [@"自动过期周期 · 录制完成后开始计时" drawAtPoint:NSMakePoint(20, 26) withAttributes:smallAttrs];
        [@"搜索 OCR 文字或来源应用 · 300 条" drawAtPoint:NSMakePoint(20, 68) withAttributes:smallAttrs];
        NSGraphicsContext.currentContext = prev2;
        CGImageRef smallImg = CGBitmapContextCreateImage(cg2);
        CGContextRelease(cg2);
        assert(smallImg);
        NSDictionary *smallRes = SNRecognizeImage(smallImg, nil);
        CGImageRelease(smallImg);
        assert([smallRes isKindOfClass:NSDictionary.class] && !smallRes[@"error"]);
        NSString *smallText = smallRes[@"text"];
        assert([smallText containsString:@"自动过期周期"]);
        assert([smallText containsString:@"录制完成后"]);
        assert([smallText containsString:@"搜索"]);
        assert([smallText containsString:@"OCR"]);
        // Verify zero Cyrillic hallucination characters (U+0400..U+04FF).
        for (NSUInteger i = 0; i < smallText.length; i++) {
            unichar ch = [smallText characterAtIndex:i];
            assert(!(ch >= 0x0400 && ch <= 0x04FF));
        }
        printf("Vision OCR 1x small dark-mode test passed: %s\\n", smallText.UTF8String);

        // Verify nil-safe font and attribute dictionary helpers never throw NSInvalidArgumentException.
        assert(SNSystemFont(0, NSFontWeightMedium) != nil);
        assert(SNSystemFont(-10, NSFontWeightMedium) != nil);
        assert(SNSystemFont(NAN, NSFontWeightMedium) != nil);
        assert(SNSystemFont(INFINITY, NSFontWeightMedium) != nil);
        assert(SNMonoDigitFont(11.5, NSFontWeightMedium) != nil);
        assert(SNMonoDigitFont(NAN, NSFontWeightMedium) != nil);
        assert(SNMonoFont(0, NSFontWeightRegular) != nil);
        NSDictionary *emptyAttrs = SNTextAttrs(nil, nil, nil);
        assert(emptyAttrs != nil && emptyAttrs.count == 0);
        NSDictionary *fullAttrs = SNTextAttrs(SNMonoDigitFont(11.5, NSFontWeightMedium), NSColor.whiteColor, nil);
        assert(fullAttrs[NSFontAttributeName] != nil && fullAttrs[NSForegroundColorAttributeName] != nil);
    }
    return 0;
}
`);
    const binary = join(dir, "ocr-test");
    execFileSync("clang", [
      "-Wall", "-Wextra", "-Werror", "-fobjc-arc", "-fblocks", "-mmacosx-version-min=15.0",
      harness, "-I", "src-tauri/native/macos",
      "-framework", "AppKit", "-framework", "CoreImage", "-framework", "Vision", "-framework", "CoreGraphics",
      "-o", binary,
    ]);
    execFileSync(binary, { stdio: "inherit", timeout: 90000 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

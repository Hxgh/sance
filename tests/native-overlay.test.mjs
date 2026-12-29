import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

test("macOS native regressions keep fullscreen bar fallback and guarded double-click undo", () => {
  const recording = readFileSync("src-tauri/native/macos/Recording.m", "utf8");
  const overlay = readFileSync("src-tauri/native/macos/Overlay.m", "utf8");
  if (!/CGFloat x0 = round\(NSMidX\(work\) - w \/ 2\.0\)[\s\S]*return CGRectMake\(x0, y0/.test(recording))
    throw new Error("barFrame fullscreen fallback missing");
  if (!/BOOL justPointTool = s\.activeTool == SNToolPen/.test(overlay))
    throw new Error("double-click annotation guard missing");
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
    execFileSync(binary, { stdio: "inherit", timeout: 20000 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

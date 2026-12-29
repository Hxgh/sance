#import "SanceNative.h"
#import <AVFoundation/AVFoundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <VideoToolbox/VideoToolbox.h>
#import <ImageIO/ImageIO.h>

static NSData *thumbnail(CVPixelBufferRef buffer) {
    CGImageRef frame = NULL;
    if (VTCreateCGImageFromCVPixelBuffer(buffer, NULL, &frame) != noErr)
        return nil;
    CGFloat w = CGImageGetWidth(frame), h = CGImageGetHeight(frame);
    CGFloat scale = MIN(1, 320 / MAX(w, h));
    w = MAX(1, round(w * scale));
    h = MAX(1, round(h * scale));
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = CGBitmapContextCreate(NULL, w, h, 8, 0, space, (CGBitmapInfo)kCGImageAlphaNoneSkipLast);
    CGColorSpaceRelease(space);
    if (!ctx) {
        CGImageRelease(frame);
        return nil;
    }
    CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), frame);
    CGImageRelease(frame);
    CGImageRef small = CGBitmapContextCreateImage(ctx);
    CGContextRelease(ctx);
    NSMutableData *data = [NSMutableData data];
    CGImageDestinationRef dest = CGImageDestinationCreateWithData(
        (__bridge CFMutableDataRef)data, (__bridge CFStringRef)UTTypePNG.identifier, 1, NULL);
    if (dest && small)
        CGImageDestinationAddImage(dest, small, NULL);
    BOOL ok = dest && small && CGImageDestinationFinalize(dest);
    if (dest) CFRelease(dest);
    CGImageRelease(small);
    return ok ? data : nil;
}

static uint64_t fileBytes(NSURL *url) {
    return [NSFileManager.defaultManager attributesOfItemAtPath:url.path error:nil].fileSize;
}

// ScreenCaptureKit omits unchanged frames. Sample the decoded timeline at
// fixed intervals, holding only the current image and one look-ahead sample.
static BOOL writeGIF(AVAsset *asset, AVAssetTrack *track, NSURL *url, int count, int fps) {
    AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:asset error:nil];
    AVAssetReaderTrackOutput *output = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:track
        outputSettings:@{(id)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_32BGRA)}];
    output.alwaysCopiesSampleData = NO;
    if (![reader canAddOutput:output])
        return NO;
    [reader addOutput:output];
    if (![reader startReading])
        return NO;
    CGImageDestinationRef dest = CGImageDestinationCreateWithURL(
        (__bridge CFURLRef)url, (__bridge CFStringRef)UTTypeGIF.identifier, count, NULL);
    if (!dest)
        return NO;
    NSDictionary *loop = @{(id)kCGImagePropertyGIFDictionary:@{(id)kCGImagePropertyGIFLoopCount:@0}};
    NSDictionary *delay = @{(id)kCGImagePropertyGIFDictionary:@{(id)kCGImagePropertyGIFDelayTime:@(1.0 / fps)}};
    CGImageDestinationSetProperties(dest, (__bridge CFDictionaryRef)loop);
    CMSampleBufferRef next = [output copyNextSampleBuffer];
    CGImageRef image = NULL;
    BOOL ok = YES;
    for (int i = 0; i < count && ok; i++) {
        @autoreleasepool {
            while (next && (!image || CMTimeCompare(CMSampleBufferGetPresentationTimeStamp(next),
                                                     CMTimeMake(i, fps)) <= 0)) {
                CGImageRelease(image);
                image = NULL;
                OSStatus status = VTCreateCGImageFromCVPixelBuffer(
                    CMSampleBufferGetImageBuffer(next), NULL, &image);
                CFRelease(next);
                next = status == noErr ? [output copyNextSampleBuffer] : NULL;
            }
            ok = image && reader.status != AVAssetReaderStatusFailed;
            if (ok)
                CGImageDestinationAddImage(dest, image, (__bridge CFDictionaryRef)delay);
        }
    }
    if (next) CFRelease(next);
    CGImageRelease(image);
    ok = ok && CGImageDestinationFinalize(dest);
    CFRelease(dest);
    return ok;
}

static NSPanel *recordPanel(CGRect frame) {
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hasShadow = NO;
    panel.animationBehavior = NSWindowAnimationBehaviorNone;
    panel.hidesOnDeactivate = NO;
    panel.level = NSScreenSaverWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                               NSWindowCollectionBehaviorFullScreenAuxiliary;
    return panel;
}

@interface SNRecordBorder : NSView
@end
@implementation SNRecordBorder
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    [NSColor.systemRedColor setStroke];
    NSBezierPath *path = [NSBezierPath bezierPathWithRect:NSInsetRect(self.bounds, 1.25, 1.25)];
    path.lineWidth = 1.5;
    [path stroke];
}
@end

// AppKit coordinates, with the origin at bottom left.
static CGRect barFrame(CGRect area, CGRect work) {
    CGFloat w = 172, h = 32;
    CGFloat x = MAX(NSMinX(work), MIN(NSMaxX(area) - w, NSMaxX(work) - w));
    CGFloat y = MAX(NSMinY(work), MIN(NSMinY(area), NSMaxY(work) - h));
    CGRect candidates[] = {CGRectMake(x, NSMinY(area) - h - 6, w, h),
                           CGRectMake(x, NSMaxY(area) + 6, w, h),
                           CGRectMake(NSMinX(area) - w - 6, y, w, h),
                           CGRectMake(NSMaxX(area) + 6, y, w, h)};
    for (int i = 0; i < 4; i++)
        if (CGRectContainsRect(work, candidates[i]))
            return candidates[i];
    return CGRectZero;
}

@class SNRecorder;
static SNRecorder *activeRecording; // main thread only

@interface SNRecorder : NSObject <SCStreamOutput, SCStreamDelegate> {
    // AppKit state is main-thread only. All stream/writer transitions and
    // sample callbacks are serialized on _queue, including asynchronous replies.
    NSPanel *_border, *_bar;
    NSTextField *_timerLabel;
    NSButton *_pause, *_cancel;
    NSTimer *_timer;
    BOOL _english;
    double _confirmUntil;
    dispatch_queue_t _queue;
    SCStream *_stream;
    AVAssetWriter *_writer;
    AVAssetWriterInput *_input;
    NSURL *_path, *_movie;
    NSData *_thumb;
    BOOL _gif, _ending, _paused;
    int _fps, _width, _height;
    uint64_t _maxBytes;
    double _deadline, _limit, _start, _pauseAt, _offset, _last;
}
@property uint64_t session;
- (id)start:(NSDictionary *)args;
- (void)command:(NSString *)op;
@end

@implementation SNRecorder
- (void)showBar:(CGRect)frame {
    if (CGRectIsEmpty(frame))
        return;
    _bar = recordPanel(frame);
    NSView *view = _bar.contentView;
    view.wantsLayer = YES;
    view.layer.backgroundColor = [NSColor colorWithWhite:0.09 alpha:0.94].CGColor;
    view.layer.borderWidth = 1 / _bar.backingScaleFactor;
    view.layer.borderColor = [NSColor colorWithWhite:1 alpha:0.22].CGColor;
    _timerLabel = [NSTextField labelWithString:@"● 00:00"];
    _timerLabel.frame = NSMakeRect(9, 8, 70, 17);
    _timerLabel.font = [NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium];
    _timerLabel.textColor = NSColor.systemRedColor;
    [view addSubview:_timerLabel];
    NSArray *icons = @[@"pause.fill", @"stop.fill", @"xmark"];
    NSArray *tips = _english ? @[@"Pause", @"Stop and save", @"Discard"]
                             : @[@"暂停", @"停止并保存", @"取消录制"];
    for (int i = 0; i < 3; i++) {
        NSButton *button = [NSButton buttonWithImage:SNSymbol(icons[i], 12, NSFontWeightMedium)
                                              target:self action:@selector(pressed:)];
        button.bordered = NO;
        button.contentTintColor = NSColor.whiteColor;
        button.frame = NSMakeRect(78 + i * 30, 1, 30, 30);
        button.toolTip = tips[i];
        [view addSubview:button];
        if (i == 0) _pause = button;
        if (i == 2) _cancel = button;
    }
    [_bar orderFrontRegardless];
}
- (void)pressed:(NSButton *)button {
    if (button == _cancel && NSProcessInfo.processInfo.systemUptime >= _confirmUntil) {
        _confirmUntil = NSProcessInfo.processInfo.systemUptime + 3;
        _cancel.image = SNSymbol(@"trash.fill", 12, NSFontWeightMedium);
        _cancel.contentTintColor = NSColor.systemRedColor;
        _cancel.toolTip = _english ? @"Click again to discard" : @"再次点击放弃录制";
        return;
    }
    [self command:button == _pause ? @"toggle" : button == _cancel ? @"recordCancel" : @"recordStop"];
}

static double now(void) {
    return CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock()));
}
- (double)elapsed {
    return _thumb ? (_paused ? _pauseAt : now()) - _start - _offset : 0;
}
- (void)tick {
    if (_confirmUntil && NSProcessInfo.processInfo.systemUptime >= _confirmUntil) {
        _confirmUntil = 0;
        _cancel.image = SNSymbol(@"xmark", 12, NSFontWeightMedium);
        _cancel.contentTintColor = NSColor.whiteColor;
        _cancel.toolTip = _english ? @"Discard" : @"取消录制";
    }
    dispatch_async(_queue, ^{
        if (self->_ending)
            return;
        if (!self->_thumb && now() >= self->_deadline) {
            [self finish:NO error:@"recording_start_timeout"];
            return;
        }
        if (self->_writer.status == AVAssetWriterStatusFailed) {
            [self finish:NO error:self->_writer.error.localizedDescription ?: @"recording_writer_failed"];
            return;
        }
        double elapsed = self.elapsed;
        if (elapsed >= self->_limit || (!self->_gif && self->_thumb &&
            fileBytes(self->_movie) + 8 * 1024 * 1024 >= self->_maxBytes)) {
            [self finish:NO error:nil];
            return;
        }
        int seconds = MAX(0, (int)elapsed);
        BOOL paused = self->_paused;
        dispatch_async(dispatch_get_main_queue(), ^{
            self->_timerLabel.stringValue = [NSString stringWithFormat:@"%@ %02d:%02d",
                paused ? @"Ⅱ" : @"●", seconds / 60, seconds % 60];
        });
    });
}
- (void)command:(NSString *)op {
    dispatch_async(_queue, ^{
        if (self->_ending)
            return;
        if ([op isEqual:@"recordStop"] || [op isEqual:@"recordCancel"]) {
            [self finish:[op isEqual:@"recordCancel"] error:nil];
            return;
        }
        BOOL pause = [op isEqual:@"toggle"] ? !self->_paused : [op isEqual:@"recordPause"];
        if (!self->_thumb || pause == self->_paused)
            return;
        self->_paused = pause;
        if (pause)
            self->_pauseAt = now();
        else
            self->_offset += now() - self->_pauseAt;
        SNEmit(self.session, @{@"kind":pause ? @"record.paused" : @"record.resumed"});
        dispatch_async(dispatch_get_main_queue(), ^{
            self->_pause.image = SNSymbol(pause ? @"play.fill" : @"pause.fill", 12, NSFontWeightMedium);
            self->_pause.toolTip = pause ? (self->_english ? @"Resume" : @"继续")
                                         : (self->_english ? @"Pause" : @"暂停");
            [self tick];
        });
    });
}
- (void)screenChanged:(NSNotification *)notification {
    (void)notification;
    [self command:@"recordStop"];
}
- (id)start:(NSDictionary *)args {
    CGRect rect = SNBounds(args[@"rect"]);
    NSString *identifier = SNValue(args[@"display_id"]);
    NSScreen *screen = nil;
    NSNumber *display = nil;
    for (NSScreen *candidate in NSScreen.screens) {
        NSNumber *key = candidate.deviceDescription[@"NSScreenNumber"];
        if ((!identifier || [identifier isEqual:key.stringValue]) &&
            CGRectContainsRect(SNFlip(candidate.frame), rect)) {
            screen = candidate;
            display = key;
            break;
        }
    }
    if (!screen || rect.size.width < 16 || rect.size.height < 16)
        return SNError(@"invalid_recording_area");
    _session = [args[@"session"] unsignedLongLongValue];
    _queue = dispatch_queue_create("sance.recording", DISPATCH_QUEUE_SERIAL);
    NSDictionary *prefs = args[@"prefs"];
    _gif = [prefs[@"format"] isEqual:@"gif"];
    _fps = [prefs[@"fps"] intValue];
    _limit = [args[@"seconds"] doubleValue];
    _maxBytes = [args[@"bytes"] unsignedLongLongValue];
    _path = [NSURL fileURLWithPath:args[@"path"]];
    _movie = _gif ? [_path URLByAppendingPathExtension:@"tmp.mp4"] : _path;
    if ([NSFileManager.defaultManager fileExistsAtPath:_path.path] ||
        [NSFileManager.defaultManager fileExistsAtPath:_movie.path])
        return SNError(@"recording_path_exists");
    _english = SNRecordingEnglish();
    CGRect area = SNFlip(rect);
    _border = recordPanel(CGRectInset(area, -2, -2));
    _border.contentView = [[SNRecordBorder alloc] initWithFrame:_border.contentView.bounds];
    _border.ignoresMouseEvents = YES;
    [_border orderFrontRegardless];
    [self showBar:barFrame(area, screen.visibleFrame)];
    NSArray *excluded = @[@(_border.windowNumber), @(_bar.windowNumber)];
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(screenChanged:)
        name:NSApplicationDidChangeScreenParametersNotification object:nil];
    _deadline = now() + 15;
    _timer = [NSTimer scheduledTimerWithTimeInterval:.2 repeats:YES block:^(NSTimer *timer) {
        (void)timer;
        [self tick];
    }];
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
        completionHandler:^(SCShareableContent *content, NSError *error) {
            dispatch_async(self->_queue, ^{
                if (self->_ending)
                    return;
                for (SCDisplay *target in content.displays) {
                    if (target.displayID == display.unsignedIntValue && CGRectContainsRect(target.frame, rect)) {
                        NSMutableArray *windows = [NSMutableArray array];
                        for (SCWindow *window in content.windows)
                            if ([excluded containsObject:@(window.windowID)])
                                [windows addObject:window];
                        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target
                                                                         excludingWindows:windows];
                        CGRect local = CGRectOffset(rect, -target.frame.origin.x, -target.frame.origin.y);
                        [self begin:filter rect:local args:args];
                        return;
                    }
                }
                [self finish:NO error:error.localizedDescription ?: @"display_configuration_changed"];
            });
        }];
    return @YES;
}
- (void)begin:(SCContentFilter *)filter rect:(CGRect)rect args:(NSDictionary *)args {
    CGFloat scale = MIN(filter.pointPixelScale, [args[@"side"] doubleValue] /
                        MAX(rect.size.width, rect.size.height));
    _width = MAX(2, 2 * (int)round(rect.size.width * scale / 2));
    _height = MAX(2, 2 * (int)round(rect.size.height * scale / 2));
    SCStreamConfiguration *config = [SCStreamConfiguration new];
    config.width = _width;
    config.height = _height;
    config.sourceRect = rect;
    config.showsCursor = [args[@"prefs"][@"show_cursor"] boolValue];
    config.minimumFrameInterval = CMTimeMake(1, _fps);
    config.queueDepth = 3;
    config.pixelFormat = kCVPixelFormatType_32BGRA;
    config.colorSpaceName = kCGColorSpaceSRGB;
    _stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
    NSError *error = nil;
    _writer = [[AVAssetWriter alloc] initWithURL:_movie fileType:AVFileTypeMPEG4 error:&error];
    NSDictionary *settings = @{AVVideoCodecKey:AVVideoCodecTypeH264,
        AVVideoWidthKey:@(_width), AVVideoHeightKey:@(_height),
        AVVideoCompressionPropertiesKey:@{AVVideoExpectedSourceFrameRateKey:@(_fps),
            AVVideoAllowFrameReorderingKey:@NO, AVVideoMaxKeyFrameIntervalKey:@(_fps),
            AVVideoAverageBitRateKey:@(MIN(12000000, MAX(256000, _width * _height * _fps / 8)))}};
    _input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
    _input.expectsMediaDataInRealTime = YES;
    if (![_writer canAddInput:_input] ||
        ![_stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:_queue error:&error]) {
        [self finish:NO error:error.localizedDescription ?: @"recording_setup_failed"];
        return;
    }
    [_writer addInput:_input];
    if (![_writer startWriting]) {
        [self finish:NO error:_writer.error.localizedDescription ?: @"recording_writer_failed"];
        return;
    }
    [_writer startSessionAtSourceTime:kCMTimeZero];
    [_stream startCaptureWithCompletionHandler:^(NSError *failure) {
        if (failure)
            dispatch_async(self->_queue, ^{ [self finish:NO error:failure.localizedDescription]; });
    }];
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    dispatch_async(_queue, ^{
        [self finish:NO error:self->_thumb ? nil : error.localizedDescription];
    });
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample
        ofType:(SCStreamOutputType)type {
    if (_ending || _paused || stream != _stream || type != SCStreamOutputTypeScreen ||
        !CMSampleBufferDataIsReady(sample) || !CMSampleBufferGetImageBuffer(sample))
        return;
    NSArray *info = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    NSNumber *status = info.firstObject[SCStreamFrameInfoStatus];
    if (!status || status.integerValue != SCFrameStatusComplete)
        return;
    if (_writer.status == AVAssetWriterStatusFailed) {
        [self finish:NO error:_writer.error.localizedDescription ?: @"recording_writer_failed"];
        return;
    }
    if (!_input.readyForMoreMediaData)
        return;
    double pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample));
    if (!isfinite(pts))
        return;
    BOOL first = !_thumb;
    if (first)
        _start = pts;
    double time = pts - _start - _offset;
    if (!first && time <= _last)
        return;
    if (time >= _limit) {
        [self finish:NO error:nil];
        return;
    }
    CMSampleTimingInfo timing = {CMTimeMake(1, _fps), CMTimeMakeWithSeconds(time, 60000), kCMTimeInvalid};
    CMSampleBufferRef retimed = NULL;
    OSStatus result = CMSampleBufferCreateCopyWithNewTiming(NULL, sample, 1, &timing, &retimed);
    BOOL ok = result == noErr && [_input appendSampleBuffer:retimed];
    if (retimed) CFRelease(retimed);
    if (!ok) {
        [self finish:NO error:_writer.error.localizedDescription ?: @"recording_encode_failed"];
        return;
    }
    _last = time;
    if (first) {
        _thumb = thumbnail(CMSampleBufferGetImageBuffer(sample));
        if (!_thumb)
            [self finish:NO error:@"recording_thumbnail_failed"];
        else
            SNEmit(_session, @{@"kind":@"record.started"});
    }
}

- (void)complete:(double)duration cancelled:(BOOL)cancel error:(NSString *)error {
    if (_gif)
        [NSFileManager.defaultManager removeItemAtURL:_movie error:nil];
    if (!cancel && !error && (!fileBytes(_path) || fileBytes(_path) > _maxBytes))
        error = @"recording_limit";
    NSDictionary *event;
    if (cancel || error) {
        [NSFileManager.defaultManager removeItemAtURL:_path error:nil];
        event = cancel ? @{@"kind":@"record.cancelled"} : @{@"kind":@"record.failed", @"message":error};
    } else {
        event = @{@"kind":@"record.completed", @"width":@(_width), @"height":@(_height),
                  @"duration_ms":@(llround(duration * 1000)), @"thumb":[_thumb base64EncodedStringWithOptions:0]};
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        activeRecording = nil;
        SNEmit(self.session, event);
    });
}
- (void)exportGIF:(double)duration {
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:_movie options:nil];
    [asset loadTracksWithMediaType:AVMediaTypeVideo completionHandler:^(NSArray<AVAssetTrack *> *tracks,
                                                                       NSError *error) {
        dispatch_async(self->_queue, ^{
            int count = MAX(1, (int)round(duration * self->_fps));
            while (tracks.count && count > 0) {
                @autoreleasepool {
                    if (!writeGIF(asset, tracks.firstObject, self->_path, count, self->_fps))
                        break;
                    uint64_t bytes = fileBytes(self->_path);
                    if (bytes <= self->_maxBytes) {
                        [self complete:(double)count / self->_fps cancelled:NO error:nil];
                        return;
                    }
                    // ImageIO requires a frame count up front. Retry a shorter
                    // prefix instead of truncating an already encoded file.
                    [NSFileManager.defaultManager removeItemAtURL:self->_path error:nil];
                    count = (int)(count * self->_maxBytes * .98 / bytes);
                }
            }
            [self complete:0 cancelled:NO error:error.localizedDescription ?: @"gif_export_failed"];
        });
    }];
}
- (void)finish:(BOOL)cancel error:(NSString *)error {
    if (_ending)
        return;
    _ending = YES;
    double duration = MIN(_limit, MAX(self.elapsed, _last + 1.0 / _fps));
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSNotificationCenter.defaultCenter removeObserver:self];
        [self->_timer invalidate];
        self->_timer = nil;
        [self->_border orderOut:nil];
        [self->_bar orderOut:nil];
        self->_border = self->_bar = nil;
    });
    [_stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:nil];
    [_stream stopCaptureWithCompletionHandler:nil];
    _stream = nil;
    if (cancel || error || !_thumb || _writer.status != AVAssetWriterStatusWriting) {
        if (_writer.status == AVAssetWriterStatusWriting)
            [_writer cancelWriting];
        [self complete:0 cancelled:cancel error:error ?: _writer.error.localizedDescription ?: @"recording_empty"];
        return;
    }
    [_writer endSessionAtSourceTime:CMTimeMakeWithSeconds(duration, 60000)];
    [_input markAsFinished];
    [_writer finishWritingWithCompletionHandler:^{
        dispatch_async(self->_queue, ^{
            if (self->_writer.status != AVAssetWriterStatusCompleted)
                [self complete:0 cancelled:NO error:self->_writer.error.localizedDescription ?: @"recording_writer_failed"];
            else if (self->_gif)
                [self exportGIF:duration];
            else
                [self complete:duration cancelled:NO error:nil];
        });
    }];
}
@end

id SNRecording(NSDictionary *args) {
    NSString *op = args[@"op"];
    if ([op isEqual:@"recordStart"]) {
        if (activeRecording)
            return SNError(@"recording_busy");
        SNRecorder *recorder = [SNRecorder new];
        id result = [recorder start:args];
        if ([result isEqual:@YES])
            activeRecording = recorder;
        return result;
    }
    if (!activeRecording || activeRecording.session != [args[@"session"] unsignedLongLongValue])
        return SNError(@"recording_inactive");
    [activeRecording command:op];
    return @YES;
}

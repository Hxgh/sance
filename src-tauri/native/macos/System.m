#import "SanceNative.h"
#import <Security/Security.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <unistd.h>

@implementation SNKeyPanel
- (BOOL)canBecomeKeyWindow {
    return YES;
}
@end

void SNEmit(uint64_t ctx, NSDictionary *event) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:event options:0 error:nil];
    if (data)
        sn_event(ctx, [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding].UTF8String);
}

// Raster contains straight alpha. Core Graphics requires premultiplication.
CGImageRef SNImage(NSDictionary *args, NSData *bytes) {
    size_t w = [args[@"w"] unsignedIntValue], h = [args[@"h"] unsignedIntValue],
           stride = [args[@"stride"] unsignedLongLongValue];
    if (!w || !h || stride < w * 4 || stride > bytes.length / h)
        return NULL;
    NSMutableData *copy = [bytes mutableCopy];
    uint8_t *p = copy.mutableBytes;
    for (size_t y = 0; y < h; y++)
        for (size_t x = 0; x < w; x++) {
            uint8_t *pixel = p + y * stride + x * 4;
            if (pixel[3] != 255)
                for (int c = 0; c < 3; c++)
                    pixel[c] = (pixel[c] * pixel[3] + 127) / 255;
        }
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)copy);
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGImageRef image = CGImageCreate(w, h, 8, 32, stride, space,
                                     kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst, provider,
                                     NULL, false, kCGRenderingIntentDefault);
    CGColorSpaceRelease(space);
    CGDataProviderRelease(provider);
    return image;
}
static id secret(NSDictionary *args) {
    NSDictionary *q = @{
        (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService : @"io.hxgh.sance.secret",
        (__bridge id)kSecAttrAccount : args[@"account"]
    };
    NSMutableDictionary *query = q.mutableCopy;
    OSStatus status;
    if (!args[@"value"]) {
        query[(__bridge id)kSecReturnData] = @YES;
        CFTypeRef result = NULL;
        status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
        if (status == errSecItemNotFound)
            return NSNull.null;
        if (!status)
            return [[NSString alloc] initWithData:CFBridgingRelease(result) encoding:NSUTF8StringEncoding]
                       ?: SNError(@"keychain_encoding");
    } else if (args[@"value"] == NSNull.null) {
        status = SecItemDelete((__bridge CFDictionaryRef)q);
        if (status == errSecItemNotFound)
            return @YES;
    } else {
        NSData *valData = [args[@"value"] dataUsingEncoding:NSUTF8StringEncoding];
        if (!valData)
            return SNError(@"keychain_encoding");
        NSDictionary *attrs = @{(__bridge id)kSecValueData : valData};
        [query addEntriesFromDictionary:attrs];
        status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
        if (status == errSecDuplicateItem)
            status = SecItemUpdate((__bridge CFDictionaryRef)q, (__bridge CFDictionaryRef)attrs);
    }
    return status ? SNError([NSString stringWithFormat:@"keychain:%d", (int)status]) : @YES;
}
static id clipboard(NSDictionary *args, NSData *bytes) {
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    NSArray *rgba = args[@"color"];
    if ([args[@"op"] isEqual:@"read"]) {
        for (NSString *type in @[ NSPasteboardTypePNG, NSPasteboardTypeTIFF ]) {
            NSData *data = [pb dataForType:type];
            if (!data)
                continue;
            NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:data];
            NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            if (png)
                return @{@"png" : [png base64EncodedStringWithOptions:0]};
        }
        NSColor *c = [[NSColor colorFromPasteboard:pb] colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
        if (c)
            return @{
                @"color" : @[
                    @(lround(c.redComponent * 255)), @(lround(c.greenComponent * 255)),
                    @(lround(c.blueComponent * 255)), @(lround(c.alphaComponent * 255))
                ]
            };
        return [pb stringForType:NSPasteboardTypeString] ?: NSNull.null;
    }
    if (bytes.length) {
        NSData *tiff = [[NSBitmapImageRep imageRepWithData:bytes] TIFFRepresentation];
        [pb clearContents];
        // Pasteboard providers may retain their payload beyond the Rust call.
        if (![pb setData:[NSData dataWithBytes:bytes.bytes length:bytes.length] forType:NSPasteboardTypePNG])
            return SNError(@"clipboard_png");
        if (tiff)
            [pb setData:tiff forType:NSPasteboardTypeTIFF];
    } else {
        [pb clearContents];
        if (rgba) {
            NSColor *c = [NSColor colorWithSRGBRed:[rgba[0] doubleValue] / 255
                                             green:[rgba[1] doubleValue] / 255
                                              blue:[rgba[2] doubleValue] / 255
                                             alpha:[rgba[3] doubleValue] / 255];
            [c writeToPasteboard:pb];
        }
        if (![pb setString:args[@"text"] forType:NSPasteboardTypeString])
            return SNError(@"clipboard_text");
    }
    return @YES;
}
BOOL SNOpenPrivacyPane(NSString *pane) {
    NSURL *url = [NSURL URLWithString:[@"x-apple.systempreferences:com.apple.preference.security?Privacy_"
                                          stringByAppendingString:pane]];
    return [NSWorkspace.sharedWorkspace openURL:url];
}

bool sn_accessibility_access(void) { return AXIsProcessTrusted(); }

static id mainCall(NSDictionary *a, NSData *bytes) {
    NSString *op = a[@"op"];
    if ([op isEqual:@"recordNotice"]) {
        SNShowRecordNotice(SNValue(a[@"text"]));
        return @YES;
    }
    if ([op hasPrefix:@"record"])
        return SNRecording(a);
    if ([op hasPrefix:@"capture"])
        return SNCapture(a);
    if ([op hasPrefix:@"pin"])
        return SNPin(a, bytes);
    if ([op isEqual:@"saveFile"]) {
        NSString *srcPath = SNValue(a[@"src"]);
        if (!srcPath.length)
            return SNError(@"file_not_found");
        NSURL *srcUrl = [NSURL fileURLWithPath:srcPath];
        NSString *ext = [SNValue(a[@"ext"]) lowercaseString] ?: @"";
        UTType *type = [ext isEqual:@"mp4"]   ? UTTypeMPEG4Movie
                       : [ext isEqual:@"gif"] ? UTTypeGIF
                                              : UTTypePNG;
        NSSavePanel *panel = NSSavePanel.savePanel;
        panel.allowedContentTypes = @[ type ];
        panel.nameFieldStringValue = SNValue(a[@"name"]) ?: @"Sance";
        if ([panel runModal] != NSModalResponseOK || !panel.URL)
            return @NO;
        NSError *error = nil;
        NSFileManager *fm = NSFileManager.defaultManager;
        NSURL *dstUrl = panel.URL;
        id srcID = [srcUrl resourceValuesForKeys:@[NSURLFileResourceIdentifierKey] error:nil][NSURLFileResourceIdentifierKey];
        id dstID = [dstUrl resourceValuesForKeys:@[NSURLFileResourceIdentifierKey] error:nil][NSURLFileResourceIdentifierKey];
        BOOL same = (srcID && dstID && [srcID isEqual:dstID]) ||
                    [srcUrl.URLByResolvingSymlinksInPath.standardizedURL.path
                        isEqual:dstUrl.URLByResolvingSymlinksInPath.standardizedURL.path];
        if (same) return @YES;
        NSURL *tmp = [[dstUrl.URLByDeletingLastPathComponent URLByAppendingPathComponent:
                       [NSString stringWithFormat:@".sance-save-%@", NSUUID.UUID.UUIDString]]
                      URLByAppendingPathExtension:dstUrl.pathExtension];
        if (![fm copyItemAtURL:srcUrl toURL:tmp error:&error])
            return SNError(error.localizedDescription ?: @"save_failed");
        BOOL replaced = [fm fileExistsAtPath:dstUrl.path]
                            ? (rename(tmp.path.fileSystemRepresentation, dstUrl.path.fileSystemRepresentation) == 0)
                            : [fm moveItemAtURL:tmp toURL:dstUrl error:&error];
        if (!replaced) {
            [fm removeItemAtURL:tmp error:nil];
            return SNError(error.localizedDescription ?: @"save_failed");
        }
        return @YES;
    }
    if (a[@"file"]) {
        NSURL *url = [NSURL fileURLWithPath:a[@"file"]];
        if ([op isEqual:@"reveal"]) {
            if (url.hasDirectoryPath)
                return [NSWorkspace.sharedWorkspace openURL:url] ? @YES : SNError(@"open_failed");
            [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[url]];
            return @YES;
        }
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        [pb clearContents];
        return [pb writeObjects:@[url]] ? @YES : SNError(@"clipboard_file");
    }
    if ([op isEqual:@"read"] || [op isEqual:@"write"])
        return clipboard(a, bytes);
    if ([op isEqual:@"save"]) {
        NSSavePanel *panel = NSSavePanel.savePanel;
        panel.allowedContentTypes = @[ UTTypePNG ];
        panel.nameFieldStringValue = a[@"name"];
        if ([panel runModal] != NSModalResponseOK)
            return @NO;
        NSError *error = nil;
        return [bytes writeToURL:panel.URL options:NSDataWritingAtomic error:&error]
                   ? @YES
                   : SNError(error.localizedDescription);
    }
    if ([op isEqual:@"ax"]) {
        if (sn_accessibility_access())
            return @YES;
        AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)
                                          @{(__bridge id)kAXTrustedCheckOptionPrompt : @YES});
        if (sn_accessibility_access())
            return @YES;
        SNOpenPrivacyPane(@"Accessibility");
        return @NO;
    }
    if ([op isEqual:@"settings"]) {
        NSString *pane =
            @{@"screen_capture" : @"ScreenCapture", @"accessibility" : @"Accessibility"}[a[@"pane"]];
        if (!pane)
            return SNError(@"invalid_pane");
        return SNOpenPrivacyPane(pane) ? @YES : SNError(@"open_settings");
    }
    return SNError(@"unknown_operation");
}
char *sn_call(const char *json, const uint8_t *bytes, size_t count) {
    @autoreleasepool {
        NSDictionary *args = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json
                                                                                    length:strlen(json)]
                                                             options:0
                                                               error:nil];
        NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:count freeWhenDone:NO];
        __block id result;
        void (^invoke)(void) = ^{
          @try {
              NSString *op = args[@"op"];
              if ([op isEqual:@"recognize"])
                  result = SNRecognize(args, data);
              else if ([op isEqual:@"recordConvertGif"])
                  result = SNConvertMp4ToGif(args);
              else if ([op isEqual:@"secret"])
                  result = secret(args);
              else if ([op isEqual:@"screen"])
                  result = SNRequestScreenCapture();
              else
                  result = mainCall(args, data);
          } @catch (NSException *exception) {
              result = SNError(exception.reason.length ? exception.reason : exception.name);
          }
        };
        if ([args[@"op"] isEqual:@"secret"] || [args[@"op"] isEqual:@"recognize"] ||
            [args[@"op"] isEqual:@"recordConvertGif"] || [args[@"op"] isEqual:@"screen"] ||
            NSThread.isMainThread)
            invoke();
        else
            dispatch_sync(dispatch_get_main_queue(), invoke);
        NSData *response = [NSJSONSerialization dataWithJSONObject:result ?: NSNull.null
                                                           options:NSJSONWritingFragmentsAllowed
                                                             error:nil];
        return response
                   ? strdup([[NSString alloc] initWithData:response encoding:NSUTF8StringEncoding].UTF8String)
                   : NULL;
    }
}
void sn_free(char *response) { free(response); }

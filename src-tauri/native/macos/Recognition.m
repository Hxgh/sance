#import "SanceNative.h"
#import <Vision/Vision.h>

id SNRecognize(NSDictionary *args, NSData *bytes) {
    CGImageRef image = SNImage(args, bytes);
    if (!image)
        return SNError(@"invalid_raster");
    id result = SNRecognizeImage(image, args[@"languages"]);
    CGImageRelease(image);
    return result;
}

id SNRecognizeImage(CGImageRef image, NSArray *languages) {
    VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
    VNRecognizeTextRequest *text = [VNRecognizeTextRequest new];
    text.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
    text.usesLanguageCorrection = YES;
    text.automaticallyDetectsLanguage = YES;
    NSError *error = nil;
    if (languages.count) {
        NSArray *supported = [text supportedRecognitionLanguagesAndReturnError:&error];
        if (!supported)
            return SNError(error.localizedDescription);
        NSMutableArray *filtered = [NSMutableArray array];
        for (NSString *language in languages)
            if ([supported containsObject:language])
                [filtered addObject:language];
        if (filtered.count)
            text.recognitionLanguages = filtered;
    }
    VNDetectBarcodesRequest *qr = [VNDetectBarcodesRequest new];
    qr.symbologies = @[ VNBarcodeSymbologyQR ];
    if (![handler performRequests:@[ text, qr ] error:&error])
        return SNError(error.localizedDescription);
    NSMutableArray *lines = [NSMutableArray array], *codes = [NSMutableArray array],
                   *blocks = [NSMutableArray array], *boxes = [NSMutableArray array];
    for (VNRecognizedTextObservation *row in text.results) {
        NSString *line = [row topCandidates:1].firstObject.string;
        if (line.length) {
            [lines addObject:line];
            // Vision boundingBox uses bottom-left normalized [0..1] coordinates; flip Y to top-left.
            CGRect bb = row.boundingBox;
            [blocks addObject:@{
                @"text" : line,
                @"x" : @(bb.origin.x),
                @"y" : @(1.0 - bb.origin.y - bb.size.height),
                @"width" : @(bb.size.width),
                @"height" : @(bb.size.height),
            }];
        }
    }
    for (VNBarcodeObservation *code in qr.results)
        if (code.payloadStringValue.length) {
            [codes addObject:code.payloadStringValue];
            CGRect b = code.boundingBox;
            [boxes addObject:@{@"text":code.payloadStringValue, @"x":@(b.origin.x),
                @"y":@(1-CGRectGetMaxY(b)), @"width":@(b.size.width), @"height":@(b.size.height)}];
        }
    return @{
        @"text" : [lines componentsJoinedByString:@"\n"],
        @"qr_payloads" : codes, @"codes": boxes,
        @"blocks" : blocks,
    };
}

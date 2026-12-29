#import "SanceNative.h"
#import <Vision/Vision.h>

id SNRecognize(NSDictionary *args, NSData *bytes) {
    CGImageRef image = SNImage(args, bytes);
    if (!image)
        return SNError(@"invalid_raster");
    VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
    CGImageRelease(image);
    VNRecognizeTextRequest *text = [VNRecognizeTextRequest new];
    text.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
    text.usesLanguageCorrection = YES;
    NSArray *languages = args[@"languages"];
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
    NSMutableArray *lines = [NSMutableArray array], *codes = [NSMutableArray array];
    for (VNRecognizedTextObservation *row in text.results) {
        NSString *line = [row topCandidates:1].firstObject.string;
        if (line.length)
            [lines addObject:line];
    }
    for (VNBarcodeObservation *code in qr.results)
        if (code.payloadStringValue.length)
            [codes addObject:code.payloadStringValue];
    return @{@"text" : [lines componentsJoinedByString:@"\n"], @"qr_payloads" : codes};
}

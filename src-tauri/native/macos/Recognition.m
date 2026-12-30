#import "SanceNative.h"
#import <Vision/Vision.h>

static BOOL isCJKChar(unichar ch) {
    return (ch >= 0x4E00 && ch <= 0x9FFF) || (ch >= 0x3400 && ch <= 0x4DBF) ||
           (ch >= 0x3000 && ch <= 0x30FF) || (ch >= 0xAC00 && ch <= 0xD7AF) ||
           (ch >= 0xFF00 && ch <= 0xFFEF);
}

static double fallbackCharWeight(unichar ch) {
    if (isCJKChar(ch))
        return 1.9;
    if (ch == ' ' || ch == 'i' || ch == 'l' || ch == 'I' || ch == '.' || ch == ',' || ch == ':' ||
        ch == ';' || ch == '\'' || ch == '!' || ch == '|')
        return 0.55;
    if (ch == 'm' || ch == 'w' || ch == 'M' || ch == 'W')
        return 1.3;
    return 1.0;
}

static NSArray<NSNumber *> *computeCharStops(VNRecognizedText *cand, NSString *line, CGRect bb) {
    NSUInteger len = line.length;
    if (!len)
        return @[];
    double *edges = calloc(len + 1, sizeof(double));
    if (!edges)
        return @[];
    edges[0] = 0.0;
    edges[len] = 1.0;
    BOOL *known = calloc(len + 1, sizeof(BOOL));
    if (!known) {
        free(edges);
        return @[];
    }
    known[0] = YES;
    known[len] = YES;

    CGFloat w = MAX(1e-6, bb.size.width);
    [line enumerateSubstringsInRange:NSMakeRange(0, len)
                             options:NSStringEnumerationByComposedCharacterSequences
                          usingBlock:^(NSString *sub, NSRange r, NSRange enc, BOOL *stop) {
                              (void)sub;
                              (void)enc;
                              (void)stop;
                              VNRectangleObservation *box = [cand boundingBoxForRange:r error:nil];
                              if (!box)
                                  return;
                              CGRect cb = box.boundingBox;
                              double x0 = (cb.origin.x - bb.origin.x) / w;
                              double x1 = (CGRectGetMaxX(cb) - bb.origin.x) / w;
                              if (isfinite(x0) && x0 >= -0.05 && x0 <= 1.05 && !known[r.location]) {
                                  edges[r.location] = fmin(1.0, fmax(0.0, x0));
                                  known[r.location] = YES;
                              }
                              NSUInteger end = NSMaxRange(r);
                              if (isfinite(x1) && x1 >= -0.05 && x1 <= 1.05 && end < len) {
                                  edges[end] = fmin(1.0, fmax(0.0, x1));
                                  known[end] = YES;
                              }
                          }];

    // Fill any unknown boundaries using weighted visual character widths, then enforce monotonicity.
    NSUInteger i = 0;
    while (i < len) {
        NSUInteger j = i + 1;
        while (j <= len && !known[j])
            j++;
        if (j > i + 1) {
            double totalW = 0.0;
            for (NSUInteger k = i; k < j; k++)
                totalW += fallbackCharWeight([line characterAtIndex:k]);
            double acc = 0.0;
            double span = fmax(0.0, edges[j] - edges[i]);
            for (NSUInteger k = i + 1; k < j; k++) {
                acc += fallbackCharWeight([line characterAtIndex:k - 1]);
                edges[k] = edges[i] + span * (totalW > 0 ? acc / totalW : (double)(k - i) / (j - i));
            }
        }
        i = j;
    }
    for (NSUInteger k = 1; k <= len; k++) {
        if (edges[k] < edges[k - 1])
            edges[k] = edges[k - 1];
        if (edges[k] > 1.0)
            edges[k] = 1.0;
    }
    edges[len] = 1.0;

    NSMutableArray<NSNumber *> *stops = [NSMutableArray arrayWithCapacity:len + 1];
    for (NSUInteger k = 0; k <= len; k++)
        [stops addObject:@(round(edges[k] * 10000.0) / 10000.0)];
    free(known);
    free(edges);
    return stops;
}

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
    text.revision = VNRecognizeTextRequestRevision3;
    text.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
    text.usesLanguageCorrection = YES;
    text.automaticallyDetectsLanguage = YES;
    // Do not drop crisp 11-13pt UI text in large screenshots.
    text.minimumTextHeight = 0.0f;

    NSError *error = nil;
    NSArray<NSString *> *supported = [text supportedRecognitionLanguagesAndReturnError:&error];
    if (supported.count) {
        // Explicit bilingual CJK + English priority prevents Vision from defaulting to en-US only.
        NSArray<NSString *> *preferred = languages.count
                                             ? languages
                                             : @[ @"zh-Hans", @"en-US", @"zh-Hant", @"ja-JP", @"ko-KR" ];
        NSMutableArray<NSString *> *filtered = [NSMutableArray array];
        for (NSString *language in preferred)
            if ([supported containsObject:language] && ![filtered containsObject:language])
                [filtered addObject:language];
        if (filtered.count)
            text.recognitionLanguages = filtered;
    }

    VNDetectBarcodesRequest *qr = [VNDetectBarcodesRequest new];
    qr.symbologies = @[ VNBarcodeSymbologyQR ];
    if (![handler performRequests:@[ text, qr ] error:&error])
        return SNError(error.localizedDescription);

    // Collect raw text blocks in top-left normalized [0..1] coordinates.
    NSMutableArray<NSMutableDictionary *> *raw = [NSMutableArray array];
    for (VNRecognizedTextObservation *row in text.results) {
        VNRecognizedText *cand = [row topCandidates:1].firstObject;
        NSString *line = cand.string;
        if (!line.length)
            continue;
        CGRect bb = row.boundingBox;
        double top = 1.0 - bb.origin.y - bb.size.height;
        [raw addObject:[@{
            @"text" : line,
            @"x" : @(bb.origin.x),
            @"y" : @(top),
            @"width" : @(bb.size.width),
            @"height" : @(bb.size.height),
            @"stops" : computeCharStops(cand, line, bb),
        } mutableCopy]];
    }

    // Group into visual rows (top-to-bottom) and sort left-to-right within each row.
    [raw sortUsingComparator:^NSComparisonResult(NSDictionary *a, NSDictionary *b) {
        double ya = [a[@"y"] doubleValue], yb = [b[@"y"] doubleValue];
        if (ya < yb) return NSOrderedAscending;
        if (ya > yb) return NSOrderedDescending;
        double xa = [a[@"x"] doubleValue], xb = [b[@"x"] doubleValue];
        return xa < xb ? NSOrderedAscending : (xa > xb ? NSOrderedDescending : NSOrderedSame);
    }];

    NSMutableArray<NSMutableArray<NSMutableDictionary *> *> *visualRows = [NSMutableArray array];
    for (NSMutableDictionary *blk in raw) {
        double y0 = [blk[@"y"] doubleValue];
        double h0 = MAX(1e-6, [blk[@"height"] doubleValue]);
        double mid0 = y0 + h0 * 0.5;
        NSMutableArray<NSMutableDictionary *> *bestRow = nil;
        double bestDist = 1e9;
        for (NSMutableArray<NSMutableDictionary *> *r in visualRows) {
            double rTop = 1e9, rBot = -1e9;
            for (NSDictionary *item in r) {
                double iy = [item[@"y"] doubleValue], ih = [item[@"height"] doubleValue];
                rTop = fmin(rTop, iy);
                rBot = fmax(rBot, iy + ih);
            }
            double rH = MAX(1e-6, rBot - rTop);
            double overlap = fmin(y0 + h0, rBot) - fmax(y0, rTop);
            double rMid = (rTop + rBot) * 0.5;
            double dist = fabs(mid0 - rMid);
            if (overlap >= 0.42 * fmin(h0, rH) && dist <= 0.55 * fmax(h0, rH) && dist < bestDist) {
                bestDist = dist;
                bestRow = r;
            }
        }
        if (bestRow)
            [bestRow addObject:blk];
        else
            [visualRows addObject:[NSMutableArray arrayWithObject:blk]];
    }

    // Sort visual rows by top coordinate and blocks inside each row left-to-right.
    [visualRows sortUsingComparator:^NSComparisonResult(NSArray *a, NSArray *b) {
        double ya = [a.firstObject[@"y"] doubleValue];
        double yb = [b.firstObject[@"y"] doubleValue];
        return ya < yb ? NSOrderedAscending : (ya > yb ? NSOrderedDescending : NSOrderedSame);
    }];

    NSMutableArray<NSString *> *textLines = [NSMutableArray array];
    NSMutableArray<NSDictionary *> *blocks = [NSMutableArray array];
    NSUInteger rowIdx = 0;
    for (NSMutableArray<NSMutableDictionary *> *r in visualRows) {
        [r sortUsingComparator:^NSComparisonResult(NSDictionary *a, NSDictionary *b) {
            double xa = [a[@"x"] doubleValue], xb = [b[@"x"] doubleValue];
            return xa < xb ? NSOrderedAscending : (xa > xb ? NSOrderedDescending : NSOrderedSame);
        }];
        NSMutableString *joined = [NSMutableString string];
        for (NSMutableDictionary *blk in r) {
            blk[@"row"] = @(rowIdx);
            [blocks addObject:blk];
            NSString *seg = blk[@"text"];
            if (joined.length && seg.length) {
                unichar prev = [joined characterAtIndex:joined.length - 1];
                unichar next = [seg characterAtIndex:0];
                if (!(isCJKChar(prev) && isCJKChar(next)))
                    [joined appendString:@" "];
            }
            [joined appendString:seg];
        }
        if (joined.length)
            [textLines addObject:joined];
        rowIdx++;
    }

    NSMutableArray *codes = [NSMutableArray array], *boxes = [NSMutableArray array];
    for (VNBarcodeObservation *code in qr.results) {
        if (code.payloadStringValue.length) {
            [codes addObject:code.payloadStringValue];
            CGRect b = code.boundingBox;
            [boxes addObject:@{
                @"text" : code.payloadStringValue,
                @"x" : @(b.origin.x),
                @"y" : @(1.0 - CGRectGetMaxY(b)),
                @"width" : @(b.size.width),
                @"height" : @(b.size.height),
                @"row" : @0,
            }];
        }
    }
    return @{
        @"text" : [textLines componentsJoinedByString:@"\n"],
        @"qr_payloads" : codes,
        @"codes" : boxes,
        @"blocks" : blocks,
    };
}

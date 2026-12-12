#import "AtlasOCR.h"
#include <tesseract/baseapi.h>
#include <tesseract/resultiterator.h>
#include <algorithm>
#include <cmath>
#include <memory>
#include <string>
#include <vector>

static void fail(NSError **error, NSInteger code, NSString *message) {
    if (error) {
        *error = [NSError errorWithDomain:@"AtlasOCRFallback" code:code
                                userInfo:@{NSLocalizedDescriptionKey: message}];
    }
}

static NSArray<NSDictionary *> *scan(tesseract::TessBaseAPI &api, const std::vector<uint8_t> &pixels,
                                     int width, int height, tesseract::PageSegMode mode) {
    api.SetPageSegMode(mode);
    api.SetImage(pixels.data(), width, height, 1, width);
    api.SetSourceResolution(200);
    if (api.Recognize(nullptr) != 0) {
        api.Clear();
        return nil;
    }
    NSMutableArray<NSDictionary *> *rows = [NSMutableArray array];
    {
        std::unique_ptr<tesseract::ResultIterator> iterator(api.GetIterator());
        if (iterator) do {
            constexpr auto level = tesseract::RIL_TEXTLINE;
            std::unique_ptr<char[]> raw(iterator->GetUTF8Text(level));
            if (!raw) continue;
            NSString *text = [[NSString stringWithUTF8String:raw.get()]
                stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
            int x, y, right, bottom;
            const double confidence = iterator->Confidence(level) / 100.0;
            if (!text.length || !std::isfinite(confidence) || confidence < 0.38 ||
                !iterator->BoundingBox(level, &x, &y, &right, &bottom) || x < 0 || y < 0 ||
                right > width || bottom > height || right <= x || bottom <= y) continue;
            [rows addObject:@{@"text": text, @"confidence": @(std::min(confidence, 1.0)),
                              @"box": @[@(double(x) / width), @(double(y) / height),
                                       @(double(right - x) / width), @(double(bottom - y) / height)]}];
        } while (rows.count < 1200 && iterator->Next(tesseract::RIL_TEXTLINE));
    }
    api.Clear();
    return rows;
}

static NSString *comparisonText(NSString *text) {
    return [[[[text precomposedStringWithCanonicalMapping]
              componentsSeparatedByCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
             filteredArrayUsingPredicate:[NSPredicate predicateWithFormat:@"length > 0"]]
            componentsJoinedByString:@" "];
}

static CGRect rect(NSArray<NSNumber *> *box) {
    return CGRectMake(box[0].doubleValue, box[1].doubleValue, box[2].doubleValue, box[3].doubleValue);
}

static bool sameRegion(CGRect first, CGRect second) {
    CGRect shared = CGRectIntersection(first, second);
    if (CGRectIsEmpty(shared)) return false;
    const auto area = [](CGRect r) {return r.size.width * r.size.height;};
    return area(shared) >= 0.7 * std::max(area(first), area(second));
}

static std::vector<std::string> numerals(NSString *text) {
    std::vector<std::string> tokens;
    std::string token;
    for (NSUInteger i = 0; i < text.length; ++i) {
        const unichar c = [text characterAtIndex:i];
        if (c >= '0' && c <= '9') {
            token.push_back((char)c);
        } else if (c >= 0x0966 && c <= 0x096F) {
            token.push_back((char)('0' + c - 0x0966));
        } else if (!token.empty()) {
            tokens.push_back(token);
            token.clear();
        }
    }
    if (!token.empty()) tokens.push_back(token);
    return tokens;
}

static bool checkNumerals(tesseract::TessBaseAPI &api, const std::vector<uint8_t> &pixels,
                          int width, int height, CGRect box, const std::vector<std::string> &expected) {
    int left = std::clamp((int)std::floor(CGRectGetMinX(box) * width), 0, width);
    int right = std::clamp((int)std::ceil(CGRectGetMaxX(box) * width), 0, width);
    int top = std::clamp((int)std::floor(CGRectGetMinY(box) * height), 0, height);
    int bottom = std::clamp((int)std::ceil(CGRectGetMaxY(box) * height), 0, height);
    if (right <= left || bottom <= top) return false;
    constexpr int pad = 16;
    constexpr int scale = 2;
    const int cropWidth = (right - left) * scale + pad * 2;
    const int cropHeight = (bottom - top) * scale + pad * 2;
    std::vector<uint8_t> crop(cropWidth * cropHeight, 255);
    for (int y = pad; y < cropHeight - pad; ++y) {
        for (int x = pad; x < cropWidth - pad; ++x) {
            crop[y * cropWidth + x] = pixels[(top + (y - pad) / scale) * width + left + (x - pad) / scale];
        }
    }
    NSArray<NSDictionary *> *lines = scan(api, crop, cropWidth, cropHeight, tesseract::PSM_SINGLE_LINE);
    return lines.count == 1 && numerals(lines[0][@"text"]) == expected;
}

@implementation AtlasOCR {
    std::unique_ptr<tesseract::TessBaseAPI> _api;
}

- (nullable instancetype)initWithDirectory:(NSString *)directory error:(NSError **)error {
    self = [super init];
    if (!self) return nil;
    _api = std::make_unique<tesseract::TessBaseAPI>();
    if (_api->Init(directory.fileSystemRepresentation, "hin+eng", tesseract::OEM_LSTM_ONLY) != 0) {
        fail(error, 1, @"Could not initialize the bundled English and Hindi OCR models");
        return nil;
    }
    _api->SetVariable("debug_file", "/dev/null");
    return self;
}

- (nullable NSData *)readImage:(CGImageRef)image error:(NSError **)error {
    const size_t width = CGImageGetWidth(image);
    const size_t height = CGImageGetHeight(image);
    if (width == 0 || height == 0 || width > 3000 || height > 3000) {
        fail(error, 2, @"OCR raster exceeds the fallback dimensions");
        return nil;
    }
    std::vector<uint8_t> pixels(width * height, 255);
    CGColorSpaceRef gray = CGColorSpaceCreateDeviceGray();
    CGContextRef canvas = CGBitmapContextCreate(pixels.data(), width, height, 8, width, gray, kCGImageAlphaNone);
    CGColorSpaceRelease(gray);
    if (!canvas) {
        fail(error, 3, @"Could not normalize the OCR raster");
        return nil;
    }
    CGContextDrawImage(canvas, CGRectMake(0, 0, width, height), image);
    CGContextRelease(canvas);
    NSArray<NSDictionary *> *page = scan(*_api, pixels, (int)width, (int)height, tesseract::PSM_AUTO);
    if (!page) {
        fail(error, 4, @"The offline OCR engine could not read this image");
        return nil;
    }
    if (!page.count) return [NSJSONSerialization dataWithJSONObject:@[] options:0 error:error];
    NSArray<NSDictionary *> *sparse = scan(*_api, pixels, (int)width, (int)height, tesseract::PSM_SPARSE_TEXT);
    if (!sparse) {
        fail(error, 4, @"The offline OCR engine could not check its reading");
        return nil;
    }

    NSMutableDictionary<NSString *, NSMutableArray<NSDictionary *> *> *byText = [NSMutableDictionary dictionary];
    for (NSDictionary *row in sparse) {
        NSString *text = comparisonText(row[@"text"]);
        if (!byText[text]) byText[text] = [NSMutableArray array];
        [byText[text] addObject:row];
    }
    // Agreement between layout modes reduces texture misreads. Both readings
    // come from one engine and one image, so the evidence stays provisional.
    NSMutableArray<NSDictionary *> *rows = [NSMutableArray array];
    NSUInteger numericChecks = 0;
    for (NSDictionary *row in page) {
        NSString *text = comparisonText(row[@"text"]);
        if ([text rangeOfCharacterFromSet:NSCharacterSet.letterCharacterSet].location == NSNotFound &&
            [text rangeOfCharacterFromSet:NSCharacterSet.decimalDigitCharacterSet].location == NSNotFound) continue;
        for (NSDictionary *other in byText[text]) {
            if (!sameRegion(rect(row[@"box"]), rect(other[@"box"]))) continue;
            const auto digits = numerals(text);
            if (!digits.empty() && (numericChecks++ >= 24 ||
                 !checkNumerals(*_api, pixels, (int)width, (int)height, rect(row[@"box"]), digits))) break;
            const double confidence = std::min([row[@"confidence"] doubleValue], [other[@"confidence"] doubleValue]);
            [rows addObject:@{@"text": row[@"text"], @"confidence": @(confidence), @"box": row[@"box"]}];
            break;
        }
    }
    return [NSJSONSerialization dataWithJSONObject:rows options:0 error:error];
}
@end

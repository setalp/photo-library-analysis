#import "AtlasFace.h"
#include <opencv2/imgcodecs.hpp>
#include <opencv2/imgproc.hpp>
#include <opencv2/objdetect/face.hpp>

static void failure(NSError **error, const std::exception &exception) {
    if (error) *error = [NSError errorWithDomain:@"LibraryAtlas.Face" code:1 userInfo:@{NSLocalizedDescriptionKey:[NSString stringWithUTF8String:exception.what()]}];
}

@implementation AtlasFace {
    cv::Ptr<cv::FaceDetectorYN> detector;
    cv::Ptr<cv::FaceRecognizerSF> recognizer;
}
- (instancetype)initWithDirectory:(NSString *)directory error:(NSError **)error {
    self = [super init];
    if (self) {
        try {
            // Backend development defaults; identity policy lives in Rust and is
            // independently versioned. No participant-derived thresholds.
            detector = cv::FaceDetectorYN::create([[directory stringByAppendingPathComponent:@"yunet.onnx"] fileSystemRepresentation], "", {320,320}, 0.9, 0.3, 5000);
            recognizer = cv::FaceRecognizerSF::create([[directory stringByAppendingPathComponent:@"sface.onnx"] fileSystemRepresentation], "");
            cv::setNumThreads(2);
        } catch (const std::exception &e) { failure(error,e); return nil; }
    }
    return self;
}
- (NSData *)inspect:(CGImageRef)image error:(NSError **)error {
    try {
        int width = (int)CGImageGetWidth(image), height = (int)CGImageGetHeight(image);
        cv::Mat rgba(height,width,CV_8UC4);
        CGColorSpaceRef colors = CGColorSpaceCreateDeviceRGB();
        CGContextRef context = CGBitmapContextCreate(rgba.data,width,height,8,rgba.step,colors,kCGImageAlphaNoneSkipLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(colors);
        if (!context) throw std::runtime_error("Cannot allocate face bitmap");
        CGContextDrawImage(context,CGRectMake(0,0,width,height),image);
        CGContextRelease(context);
        cv::Mat bgr,rows;
        cv::cvtColor(rgba,bgr,cv::COLOR_RGBA2BGR);
        detector->setInputSize(bgr.size()); detector->detect(bgr,rows);
        NSMutableArray *faces = [NSMutableArray array];
        for (int i=0;i<rows.rows;i++) {
            cv::Mat row = rows.row(i),aligned,embedding;
            const float *point = row.ptr<float>();
            cv::Rect box = cv::Rect((int)point[0],(int)point[1],(int)point[2],(int)point[3]) & cv::Rect(0,0,width,height);
            if (box.width<12 || box.height<12) continue;
            recognizer->alignCrop(bgr,row,aligned); recognizer->feature(aligned,embedding); cv::normalize(embedding,embedding);
            NSMutableArray *vector = [NSMutableArray array];
            for (size_t j=0;j<embedding.total();j++) [vector addObject:@(embedding.ptr<float>()[j])];
            // Embedding reliability hints for clustering: shorter box side in
            // pixels and Laplacian variance (focus) of the aligned crop.
            cv::Mat gray,edges; cv::Scalar mean,deviation;
            cv::cvtColor(aligned,gray,cv::COLOR_BGR2GRAY); cv::Laplacian(gray,edges,CV_64F);
            cv::meanStdDev(edges,mean,deviation);
            double sharpness = deviation[0]*deviation[0];
            cv::Mat thumb; cv::resize(bgr(box),thumb,{112,112});
            std::vector<uchar> bytes; cv::imencode(".jpg",thumb,bytes);
            NSData *data = [NSData dataWithBytes:bytes.data() length:bytes.size()];
            [faces addObject:@{@"box":@[@((double)box.x/width),@((double)box.y/height),@((double)box.width/width),@((double)box.height/height)],
                @"detection_confidence":@(point[14]),@"pixels":@(MIN(box.width,box.height)),@"sharpness":@(sharpness),@"embedding":vector,@"thumbnail":[data base64EncodedStringWithOptions:0]}];
        }
        return [NSJSONSerialization dataWithJSONObject:faces options:0 error:error];
    } catch (const std::exception &e) {failure(error,e);return nil;}
}
@end

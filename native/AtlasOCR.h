#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>

NS_ASSUME_NONNULL_BEGIN
@interface AtlasOCR : NSObject
- (nullable instancetype)initWithDirectory:(NSString *)directory error:(NSError **)error;
- (nullable NSData *)readImage:(CGImageRef)image error:(NSError **)error;
@end
NS_ASSUME_NONNULL_END

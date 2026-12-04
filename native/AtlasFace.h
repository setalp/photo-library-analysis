#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
NS_ASSUME_NONNULL_BEGIN
@interface AtlasFace : NSObject
- (nullable instancetype)initWithDirectory:(NSString *)directory error:(NSError **)error;
- (nullable NSData *)inspect:(CGImageRef)image error:(NSError **)error;
@end
NS_ASSUME_NONNULL_END

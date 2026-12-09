#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

extern NSErrorDomain const GustModuleErrorDomain;
extern NSString *const GustModuleErrorOriginKey;
extern NSString *const GustModuleErrorRequestIndexKey;

typedef NS_ERROR_ENUM(GustModuleErrorDomain, GustModuleError) {
    GustModuleErrorInvalidURL = 1,
    GustModuleErrorOriginPolicy,
    GustModuleErrorTransfer,
    GustModuleErrorResponse,
    GustModuleErrorSizeLimit,
    GustModuleErrorGraphLimit,
    GustModuleErrorParse,
};

// Returns the entry key followed by an array of [key, source, edges] records.
// Each edge is [source specifier, resolved key].
NSArray *_Nullable GustLoadModuleGraph(NSString *documentURL, NSString *input,
                                      BOOL inlineModule, NSUInteger slot);

// Diagnostics contain a fixed description, an HTTPS origin where available,
// and the graph-local request index. Index zero identifies an inline entry.
NSArray *_Nullable GustLoadModuleGraphWithError(NSString *documentURL, NSString *input,
                                               BOOL inlineModule, NSUInteger slot,
                                               NSError *_Nullable *_Nullable error);

NSArray *_Nullable GustLoadDynamicModuleGraph(NSString *documentURL, NSString *referrer,
                                               NSString *specifier, BOOL (^isCancelled)(void),
                                               NSError *_Nullable *_Nullable error);

NS_ASSUME_NONNULL_END

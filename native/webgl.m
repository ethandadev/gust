#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdint.h>
#include <stddef.h>

// A private offscreen RGBA8 target. All calls on a context must be serialized.
@interface GustWebGLSurface : NSObject
@property(nonatomic, strong) id<MTLCommandQueue> queue;
@property(nonatomic, strong) id<MTLTexture> texture;
@property(nonatomic, strong) id<MTLRenderPipelineState> pipeline;
@end
@implementation GustWebGLSurface
@end

void *gust_webgl_create(uint32_t width, uint32_t height) {
    @autoreleasepool {
        if (!width || !height || width > 16384 || height > 16384 ||
            (uint64_t)width * height > 16u * 1024u * 1024u) return NULL;
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        id<MTLCommandQueue> queue = [device newCommandQueue];
        MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm width:width height:height mipmapped:NO];
        desc.usage = MTLTextureUsageRenderTarget;
        desc.storageMode = MTLStorageModeShared;
        id<MTLTexture> texture = [device newTextureWithDescriptor:desc];
        // This is an intentionally small fixed shader, not a GLSL compiler. The
        // caller supplies clip-space positions and a single RGBA color.
        NSString *source = @"#include <metal_stdlib>\n"
            "using namespace metal;\n"
            "vertex float4 gust_vertex(uint id [[vertex_id]], const device float4 *p [[buffer(0)]]) { float4 v = p[id]; v.z = (v.z + v.w) * 0.5; return v; }\n"
            "fragment float4 gust_fragment(constant float4 &c [[buffer(0)]]) { return c; }\n";
        NSError *error = nil;
        id<MTLLibrary> library = [device newLibraryWithSource:source options:nil error:&error];
        MTLRenderPipelineDescriptor *pipelineDesc = [MTLRenderPipelineDescriptor new];
        pipelineDesc.vertexFunction = [library newFunctionWithName:@"gust_vertex"];
        pipelineDesc.fragmentFunction = [library newFunctionWithName:@"gust_fragment"];
        pipelineDesc.colorAttachments[0].pixelFormat = MTLPixelFormatRGBA8Unorm;
        id<MTLRenderPipelineState> pipeline = [device newRenderPipelineStateWithDescriptor:pipelineDesc error:&error];
        if (!queue || !texture || !pipeline) return NULL;
        GustWebGLSurface *surface = [GustWebGLSurface new];
        surface.queue = queue;
        surface.texture = texture;
        surface.pipeline = pipeline;
        return (__bridge_retained void *)surface;
    }
}

int gust_webgl_draw_triangles(void *handle, const float *positions, size_t count, const float *color) {
    @autoreleasepool {
        if (!handle || !positions || !color || !count || count % 3 || count > SIZE_MAX / (4 * sizeof(float))) return 0;
        GustWebGLSurface *surface = (__bridge GustWebGLSurface *)handle;
        id<MTLBuffer> vertices = [surface.queue.device newBufferWithBytes:positions
                                                                  length:count * 4 * sizeof(float)
                                                                 options:MTLResourceStorageModeShared];
        if (!vertices) return 0;
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = surface.texture;
        pass.colorAttachments[0].loadAction = MTLLoadActionLoad;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        id<MTLCommandBuffer> command = [surface.queue commandBuffer];
        id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
        if (!command || !encoder) return 0;
        [encoder setRenderPipelineState:surface.pipeline];
        [encoder setVertexBuffer:vertices offset:0 atIndex:0];
        [encoder setFragmentBytes:color length:4 * sizeof(float) atIndex:0];
        [encoder drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:count];
        [encoder endEncoding];
        [command commit];
        [command waitUntilCompleted];
        return command.status == MTLCommandBufferStatusCompleted;
    }
}

void gust_webgl_destroy(void *handle) {
    if (handle) { __unused id surface = (__bridge_transfer id)handle; }
}

int gust_webgl_clear(void *handle, double red, double green, double blue, double alpha) {
    @autoreleasepool {
        if (!handle) return 0;
        GustWebGLSurface *surface = (__bridge GustWebGLSurface *)handle;
        MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
        pass.colorAttachments[0].texture = surface.texture;
        pass.colorAttachments[0].loadAction = MTLLoadActionClear;
        pass.colorAttachments[0].storeAction = MTLStoreActionStore;
        pass.colorAttachments[0].clearColor = MTLClearColorMake(red, green, blue, alpha);
        id<MTLCommandBuffer> command = [surface.queue commandBuffer];
        id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
        if (!command || !encoder) return 0;
        [encoder endEncoding];
        [command commit];
        [command waitUntilCompleted];
        return command.status == MTLCommandBufferStatusCompleted;
    }
}

int gust_webgl_read_rgba(void *handle, uint8_t *bytes, size_t length) {
    @autoreleasepool {
        if (!handle || !bytes) return 0;
        GustWebGLSurface *surface = (__bridge GustWebGLSurface *)handle;
        NSUInteger width = surface.texture.width, height = surface.texture.height;
        if (length != width * height * 4) return 0;
        [surface.texture getBytes:bytes bytesPerRow:width * 4 fromRegion:MTLRegionMake2D(0, 0, width, height) mipmapLevel:0];
        return 1;
    }
}

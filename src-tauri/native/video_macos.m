#import <AppKit/AppKit.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreMediaIO/CMIOHardware.h>
#import <IOSurface/IOSurface.h>
#import <VideoToolbox/VideoToolbox.h>
#import <mach/mach.h>
#import <stdatomic.h>
#import <unistd.h>

#define RELEASE(x)                                                                                           \
    do {                                                                                                     \
        if (x)                                                                                               \
            CFRelease(x);                                                                                    \
    } while (0)
#define W 1920
#define H 1080
typedef struct {
    VTDecompressionSessionRef decoder;
    CMVideoFormatDescriptionRef format;
    VTPixelTransferSessionRef transfer;
    CVPixelBufferPoolRef pool;
} Decoder;

void pc_free(Decoder *d) {
    if (!d)
        return;
    if (d->decoder) {
        VTDecompressionSessionWaitForAsynchronousFrames(d->decoder);
        VTDecompressionSessionInvalidate(d->decoder);
        CFRelease(d->decoder);
    }
    if (d->transfer)
        VTPixelTransferSessionInvalidate(d->transfer);
    RELEASE(d->transfer);
    RELEASE(d->format);
    if (d->pool)
        CVPixelBufferPoolFlush(d->pool, kCVPixelBufferPoolFlushExcessBuffers);
    RELEASE(d->pool);
    free(d);
}

static NSDictionary *attributes(void) {
    return @{
        (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA),
        (id)kCVPixelBufferWidthKey : @W,
        (id)kCVPixelBufferHeightKey : @H,
        (id)kCVPixelBufferIOSurfacePropertiesKey : @{}
    };
}

static OSStatus newFrame(Decoder *d, CVPixelBufferRef *out) {
    NSDictionary *limit = @{(id)kCVPixelBufferPoolAllocationThresholdKey : @5};
    OSStatus s = d ? CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(NULL, d->pool,
                                                                         (__bridge CFDictionaryRef)limit, out)
                   : CVPixelBufferCreate(NULL, W, H, kCVPixelFormatType_32BGRA,
                                         (__bridge CFDictionaryRef)attributes(), out);
    if (s)
        return s;
    CVPixelBufferRef b = *out;
    CVBufferRemoveAllAttachments(b);
    if (!CVPixelBufferGetIOSurface(b))
        return -10;
    if ((s = CVPixelBufferLockBaseAddress(b, 0)))
        return s;
    size_t pitch = CVPixelBufferGetBytesPerRow(b);
    uint8_t *p = CVPixelBufferGetBaseAddress(b);
    uint32_t black = 0xff000000;
    for (size_t y = 0; y < H; y++, p += pitch) {
        memset_pattern4(p, &black, W * 4);
        if (pitch > W * 4)
            memset(p + W * 4, 0, pitch - W * 4);
    }
    return CVPixelBufferUnlockBaseAddress(b, 0);
}

OSStatus pc_black(CVPixelBufferRef *out) {
    @autoreleasepool {
        return newFrame(NULL, out);
    }
}
void pc_pixel_free(CVPixelBufferRef b) { RELEASE(b); }

OSStatus pc_decoder(const uint8_t **params, const size_t *sizes, int count, int width, int height,
                    bool requireHardware, Decoder **result, bool *hardware) {
    @autoreleasepool {
        Decoder *d = calloc(1, sizeof(*d));
        if (!d)
            return -1;
        *result = d;
        OSStatus s = count == 2 ? CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, count, params,
                                                                                      sizes, 4, &d->format)
                                : CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                                      NULL, count, params, sizes, 4, NULL, &d->format);
        if (s)
            return s;
        CMVideoDimensions dim = CMVideoFormatDescriptionGetDimensions(d->format);
        if (dim.width != width || dim.height != height)
            return -11;
        NSDictionary *spec = @{
            (id)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder : @YES,
            (id)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder : @(requireHardware)
        };
        NSDictionary *attrs = @{
            (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
            (id)kCVPixelBufferPixelFormatTypeKey : @[
                @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
                @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)
            ]
        };
        s = VTDecompressionSessionCreate(NULL, d->format, (__bridge CFDictionaryRef)spec,
                                         (__bridge CFDictionaryRef)attrs, NULL, &d->decoder);
        if (s)
            return s;
        VTSessionSetProperty(d->decoder, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);
        CFTypeRef flag = NULL;
        VTSessionCopyProperty(d->decoder, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
                              NULL, &flag);
        *hardware = flag && CFEqual(flag, kCFBooleanTrue);
        RELEASE(flag);
        if (requireHardware && !*hardware)
            return -12;
        s = VTPixelTransferSessionCreate(NULL, &d->transfer);
        if (s)
            return s;
        NSDictionary *props = @{
            (id)kVTPixelTransferPropertyKey_ScalingMode : (id)kVTScalingMode_Letterbox,
            (id)kVTPixelTransferPropertyKey_DestinationColorPrimaries :
                (id)kCVImageBufferColorPrimaries_ITU_R_709_2,
            (id)kVTPixelTransferPropertyKey_DestinationTransferFunction :
                (id)kCVImageBufferTransferFunction_ITU_R_709_2,
            (id)kVTPixelTransferPropertyKey_DestinationPixelAspectRatio : @{
                (id)kCVImageBufferPixelAspectRatioHorizontalSpacingKey : @1,
                (id)kCVImageBufferPixelAspectRatioVerticalSpacingKey : @1
            }
        };
        if ((s = VTSessionSetProperties(d->transfer, (__bridge CFDictionaryRef)props)))
            return s;
        return CVPixelBufferPoolCreate(NULL, NULL, (__bridge CFDictionaryRef)attributes(), &d->pool);
    }
}

static OSStatus convert(Decoder *d, CVPixelBufferRef src, CVPixelBufferRef *out) {
    if (@available(macOS 12.0, *)) {
        CFTypeRef t = CVBufferCopyAttachment(src, kCVImageBufferTransferFunctionKey, NULL);
        CFTypeRef p = CVBufferCopyAttachment(src, kCVImageBufferColorPrimariesKey, NULL);
        CFTypeRef m = CVBufferCopyAttachment(src, kCVImageBufferYCbCrMatrixKey, NULL);
        bool unsupported = (t && (CFEqual(t, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ) ||
                                   CFEqual(t, kCVImageBufferTransferFunction_ITU_R_2100_HLG))) ||
                           (p && CFEqual(p, kCVImageBufferColorPrimaries_ITU_R_2020)) ||
                           (m && CFEqual(m, kCVImageBufferYCbCrMatrix_ITU_R_2020));
        if (!m)
            CVBufferSetAttachment(src, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                                  kCVAttachmentMode_ShouldPropagate);
        RELEASE(t);
        RELEASE(p);
        RELEASE(m);
        if (unsupported)
            return -13;
    } else {
        return -22;
    }
    OSStatus s = newFrame(d, out);
    if (s == kCVReturnWouldExceedAllocationThreshold)
        return 0; // No output this time. Never allocate beyond the pool budget.
    if (s)
        return s;
    return VTPixelTransferSessionTransferImage(d->transfer, src, *out);
}

// The synchronous call runs on the decoder thread. No borrowed input or Rust callback survives it.
OSStatus pc_decode(Decoder *d, const uint8_t *bytes, size_t size, int64_t pts, bool key,
                   CVPixelBufferRef *out) {
    @autoreleasepool {
        CMBlockBufferRef block = NULL;
        OSStatus s = CMBlockBufferCreateWithMemoryBlock(NULL, NULL, size, NULL, NULL, 0, size, 0, &block);
        if (s)
            return s;
        s = CMBlockBufferReplaceDataBytes(bytes, block, 0, size);
        CMSampleBufferRef sample = NULL;
        CMSampleTimingInfo timing = {kCMTimeInvalid, CMTimeMake(pts, 1000000), kCMTimeInvalid};
        if (!s)
            s = CMSampleBufferCreateReady(NULL, block, d->format, 1, 1, &timing, 1, &size, &sample);
        CFRelease(block);
        if (s)
            return s;
        if (!key) {
            CFArrayRef a = CMSampleBufferGetSampleAttachmentsArray(sample, true);
            CFDictionarySetValue((CFMutableDictionaryRef)CFArrayGetValueAtIndex(a, 0),
                                 kCMSampleAttachmentKey_NotSync, kCFBooleanTrue);
        }
        __block OSStatus status = 0;
        __block CVPixelBufferRef image = NULL;
        s = VTDecompressionSessionDecodeFrameWithOutputHandler(
            d->decoder, sample, 0, NULL,
            ^(OSStatus err, VTDecodeInfoFlags flags, CVImageBufferRef b, CMTime time, CMTime duration) {
              (void)flags;
              (void)time;
              (void)duration;
              status = err;
              if (!err && b)
                  image = CVPixelBufferRetain(b);
            });
        CFRelease(sample);
        if (!s)
            s = status;
        if (!s && image)
            s = convert(d, image, out);
        RELEASE(image);
        return s;
    }
}

static OSStatus get(CMIOObjectID obj, UInt32 selector, void *out, UInt32 size) {
    CMIOObjectPropertyAddress addr = {selector, kCMIOObjectPropertyScopeGlobal,
                                      kCMIOObjectPropertyElementMain};
    UInt32 used = 0;
    return CMIOObjectGetPropertyData(obj, &addr, 0, NULL, size, &used, out);
}
static NSData *ids(CMIOObjectID obj, UInt32 selector) {
    CMIOObjectPropertyAddress addr = {selector, kCMIOObjectPropertyScopeGlobal,
                                      kCMIOObjectPropertyElementMain};
    UInt32 size = 0, used = 0;
    if (CMIOObjectGetPropertyDataSize(obj, &addr, 0, NULL, &size) || !size || size > 65536)
        return nil;
    NSMutableData *data = [NSMutableData dataWithLength:size];
    if (CMIOObjectGetPropertyData(obj, &addr, 0, NULL, size, &used, data.mutableBytes))
        return nil;
    data.length = used;
    return data;
}
static OSStatus available(CMIODeviceID dev) {
    UInt32 alive = 0;
    if (get(dev, kCMIODevicePropertyDeviceIsAlive, &alive, sizeof alive) || !alive)
        return -20;
    pid_t pid = -1;
    if (!get(dev, kCMIODevicePropertyHogMode, &pid, sizeof pid) && pid > 0 && pid != getpid())
        return -21;
    // A meeting application reading Source is allowed to start first.
    if ([NSRunningApplication runningApplicationsWithBundleIdentifier:@"com.obsproject.obs-studio"].count)
        return -21;
    return 0;
}
static OSStatus findSink(CMIODeviceID *dev, CMIOStreamID *stream) {
    NSData *devices = ids(kCMIOObjectSystemObject, kCMIOHardwarePropertyDevices);
    const UInt32 *list = devices.bytes;
    for (size_t i = 0; i < devices.length / 4; i++) {
        CFStringRef uid = NULL;
        if (get(list[i], kCMIODevicePropertyDeviceUID, &uid, sizeof uid) || !uid)
            continue;
        bool match = CFEqual(uid, CFSTR("7626645E-4425-469E-9D8B-97E0FA59AC75"));
        CFRelease(uid);
        if (!match)
            continue;
        *dev = list[i];
        NSData *streams = ids(*dev, kCMIODevicePropertyStreams);
        const UInt32 *ptr = streams.bytes;
        for (size_t j = 0; j < streams.length / 4; j++) {
            UInt32 input = 1;
            if (get(ptr[j], kCMIOStreamPropertyDirection, &input, 4) || input)
                continue;
            CMFormatDescriptionRef fmt = NULL;
            if (get(ptr[j], kCMIOStreamPropertyFormatDescription, &fmt, sizeof fmt) || !fmt)
                continue;
            CMVideoDimensions dim = CMVideoFormatDescriptionGetDimensions(fmt);
            bool ok = dim.width == W && dim.height == H &&
                      CMFormatDescriptionGetMediaSubType(fmt) == kCVPixelFormatType_32BGRA;
            CFRelease(fmt);
            if (!ok)
                continue;
            *stream = ptr[j];
            return available(*dev);
        }
        return -22;
    }
    return -20;
}
OSStatus pc_probe(void) {
    @autoreleasepool {
        CMIODeviceID dev;
        CMIOStreamID stream;
        return findSink(&dev, &stream);
    }
}

// The callback cookie is never a pointer into released session memory.
// High 32 bits identify the active session, low 32 count removals.
static _Atomic uint64_t callbacks;
static _Atomic uint32_t generation;
static _Atomic bool busy;
static _Atomic uint64_t invalidated, freed;
@interface PCSampleProbe : NSObject
@end
@implementation PCSampleProbe
- (void)dealloc {
    atomic_fetch_add(&freed, 1);
}
@end
static void invalidate(CMSampleBufferRef s, uint64_t ref) {
    (void)s;
    (void)ref;
    atomic_fetch_add(&invalidated, 1);
}
static void altered(CMIOStreamID stream, void *token, void *cookie) {
    (void)stream;
    (void)token;
    uint64_t prior = atomic_load(&callbacks);
    while ((prior >> 32) == (uintptr_t)cookie) {
        if (atomic_compare_exchange_weak(&callbacks, &prior, prior + 1))
            break;
    }
}
typedef struct {
    CMIODeviceID dev;
    CMIOStreamID stream;
    CMSimpleQueueRef queue;
    bool started;
    bool probe;
} Sink;
OSStatus pc_open(Sink **out, bool probe) {
    @autoreleasepool {
        if (atomic_exchange(&busy, true))
            return -21;
        Sink *s = calloc(1, sizeof(*s));
        if (!s) {
            atomic_store(&busy, false);
            return -1;
        }
        *out = s;
        s->probe = probe;
        OSStatus err = findSink(&s->dev, &s->stream);
        if (err)
            return err;
        uintptr_t cookie = atomic_fetch_add(&generation, 1) + 1;
        atomic_store(&callbacks, (uint64_t)cookie << 32);
        err = CMIOStreamCopyBufferQueue(s->stream, altered, (void *)cookie, &s->queue);
        if (err || !s->queue)
            return err ?: -22;
        if (CMSimpleQueueGetCapacity(s->queue) < 1)
            return -22;
        err = CMIODeviceStartStream(s->dev, s->stream);
        s->started = !err;
        return err;
    }
}
OSStatus pc_check(Sink *s) {
    @autoreleasepool {
        return available(s->dev);
    }
}
uint32_t pc_removed(void) { return (uint32_t)atomic_load(&callbacks); }
OSStatus pc_push(Sink *s, CVPixelBufferRef frame, int fps) {
    @autoreleasepool {
        if (CMSimpleQueueGetCount(s->queue) >= CMSimpleQueueGetCapacity(s->queue))
            return 1;
        CMVideoFormatDescriptionRef fmt = NULL;
        OSStatus err = CMVideoFormatDescriptionCreateForImageBuffer(NULL, frame, &fmt);
        if (err)
            return err;
        CMSampleTimingInfo t = {CMTimeMake(1, fps), CMClockGetTime(CMClockGetHostTimeClock()),
                                kCMTimeInvalid};
        CMSampleBufferRef sample = NULL;
        err = CMSampleBufferCreateForImageBuffer(NULL, frame, true, NULL, NULL, fmt, &t, &sample);
        CFRelease(fmt);
        if (err)
            return err;
        if (s->probe) {
            PCSampleProbe *p = [PCSampleProbe new];
            CMSetAttachment(sample, CFSTR("PhoneCamReleaseProbe"), (__bridge CFTypeRef)p,
                            kCMAttachmentMode_ShouldNotPropagate);
            err = CMSampleBufferSetInvalidateCallback(sample, invalidate, 0);
            if (err) {
                CFRelease(sample);
                return err;
            }
        }
        // Transfer the Create reference to the output consumer only on success.
        err = CMSimpleQueueEnqueue(s->queue, sample);
        if (err)
            CFRelease(sample);
        return err == kCMSimpleQueueError_QueueIsFull ? 1 : err;
    }
}
OSStatus pc_close(Sink *s) {
    @autoreleasepool {
        OSStatus err = 0;
        if (s->started)
            err = CMIODeviceStopStream(s->dev, s->stream);
        if (s->queue) {
            CMSimpleQueueRef other = NULL;
            OSStatus e = CMIOStreamCopyBufferQueue(s->stream, NULL, NULL, &other);
            RELEASE(other);
            if (!err)
                err = e;
            CFRelease(s->queue);
        }
        free(s);
        if (!err)
            atomic_store(&busy, false);
        return err;
    }
}

// Diagnostics for the explicitly gated synthetic integration tests.
void pc_counts(uint64_t *out) {
    out[0] = atomic_load(&invalidated);
    out[1] = atomic_load(&freed);
    mach_task_basic_info_data_t info = {0};
    mach_msg_type_number_t n = MACH_TASK_BASIC_INFO_COUNT;
    task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &n);
    out[2] = info.resident_size;
    mach_port_name_array_t names = NULL;
    mach_port_type_array_t types = NULL;
    mach_msg_type_number_t nn = 0, nt = 0;
    if (!mach_port_names(mach_task_self(), &names, &nn, &types, &nt)) {
        vm_deallocate(mach_task_self(), (vm_address_t)names, nn * sizeof(*names));
        vm_deallocate(mach_task_self(), (vm_address_t)types, nt * sizeof(*types));
    }
    out[3] = nn;
    out[4] = atomic_load(&busy);
}
uint32_t pc_inspect(CVPixelBufferRef b, int x, int y, uint8_t *out) {
    IOSurfaceRef surface = CVPixelBufferGetIOSurface(b);
    if (!surface || CVPixelBufferGetWidth(b) != W || CVPixelBufferGetHeight(b) != H ||
        CVPixelBufferGetPixelFormatType(b) != kCVPixelFormatType_32BGRA)
        return 0;
    if (CVPixelBufferLockBaseAddress(b, kCVPixelBufferLock_ReadOnly))
        return 0;
    memcpy(out, (uint8_t *)CVPixelBufferGetBaseAddress(b) + y * CVPixelBufferGetBytesPerRow(b) + 4 * x, 4);
    CVPixelBufferUnlockBaseAddress(b, kCVPixelBufferLock_ReadOnly);
    return IOSurfaceGetID(surface);
}

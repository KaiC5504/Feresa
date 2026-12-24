// The picture of one booted iOS simulator, and touches and keys into it, for Feresa's Simulator tab.
//
//   simulator <udid> <longest side in pixels>
//
// stdout: a line "\0feresa", then messages of a big-endian u32 length, a kind byte and its body, which the length
//   covers: 's' the screen's size as JSON, 'c' an avcC record, 'k' a key frame, 'd' any other frame (both AVCC).
// stdin: one JSON object a line, see `obey`. The program ends with it, or once nothing has come for a while.
// Exit code 3: the owner asked to shut the simulator down; 4: it is to be left running.
//
// It uses CoreSimulator and SimulatorKit, which are private to Xcode: there is no public way to a simulator's
// live screen without Simulator.app, which would show on the Mac's own.
#import <CoreMedia/CoreMedia.h>
#import <Foundation/Foundation.h>
#import <IOKit/ps/IOPowerSources.h>
#import <IOKit/ps/IOPSKeys.h>
#import <IOSurface/IOSurfaceObjC.h>
#import <VideoToolbox/VideoToolbox.h>
#import <dlfcn.h>
#import <mach/mach.h>
#import <objc/message.h>

@protocol Simulators
+ (id)sharedServiceContextForDeveloperDir:(NSString *)dir error:(NSError **)error;
- (id)defaultDeviceSetWithError:(NSError **)error;
- (NSArray *)devices;
- (NSUUID *)UDID;
- (NSUInteger)state;
- (id)io;
- (NSArray *)ioPorts;
- (id)descriptor;
- (IOSurface *)framebufferSurface;
- (void)registerScreenCallbacksWithUUID:(NSUUID *)uuid
                          callbackQueue:(dispatch_queue_t)queue
                          frameCallback:(void (^)(void))frame
                surfacesChangedCallback:(void (^)(void))surfaces
              propertiesChangedCallback:(void (^)(void))properties;
- (mach_port_t)lookup:(NSString *)name error:(NSError **)error;
- (id)initWithDevice:(id)device error:(NSError **)error;
- (void)sendWithMessage:(void *)message
           freeWhenDone:(BOOL)freeWhenDone
        completionQueue:(dispatch_queue_t)queue
             completion:(void (^)(NSError *))completion;
@end

typedef void *(*TouchMessage)(CGPoint *, CGPoint *, uint32_t target, uint32_t type, uint64_t edge, double w, double h);
typedef void *(*ButtonMessage)(uint32_t button, uint32_t phase, uint32_t target);
typedef void *(*KeyMessage)(uint32_t usage, uint32_t phase);

enum { kScreenTarget = 0x32, kHardwareTarget = 0x33 };
enum { kDown = 1, kUp = 2 };
// NSEventType's numbers, which SimulatorKit reads.
enum { kTouchDown = 1, kTouchUp = 2, kTouchMoved = 6 };

enum { kShutDown = 3, kKeep = 4 };
/// CoreSimulator's number for a running simulator.
enum { kBooted = 3 };

static const int kFramesUnderWay = 3;
/// The window says something every 20 s, so by then it, its PC or the network is gone.
static const double kSilentFor = 90;
static const double kLowestBattery = 0.3;

static dispatch_queue_t work, output;
static id device, screen, input;
static TouchMessage touchMessage;
static ButtonMessage buttonMessage;
static KeyMessage keyMessage;

static IOSurface *surface;
static VTCompressionSessionRef encoder;
static VTPixelTransferSessionRef scaler;
static CVPixelBufferPoolRef pool;
static int longest, width, height;
static BOOL dirty, wantsKey, resting;
static int underWay;
static CFAbsoluteTime heard;

static void die(NSString *why) {
  fprintf(stderr, "%s\n", why.UTF8String);
  exit(1);
}

static void writeAll(const void *bytes, size_t length) {
  while (length > 0) {
    ssize_t wrote = write(STDOUT_FILENO, bytes, length);
    if (wrote <= 0) exit(0);
    bytes = (const char *)bytes + wrote;
    length -= wrote;
  }
}

static void say(char kind, NSData *body) {
  uint32_t length = CFSwapInt32HostToBig((uint32_t)body.length + 1);
  NSMutableData *message = [NSMutableData dataWithBytes:&length length:4];
  [message appendBytes:&kind length:1];
  [message appendData:body];
  writeAll(message.bytes, message.length);
}

static void sayScreen(void) {
  NSDictionary *said = @{@"width" : @(width), @"height" : @(height)};
  NSData *json = [NSJSONSerialization dataWithJSONObject:said options:0 error:nil];
  dispatch_async(output, ^{ say('s', json); });
}

static void encodeNext(void);

static void encoded(void *ref, void *frame, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sample) {
  if (sample) CFRetain(sample);
  dispatch_async(output, ^{
    if (sample && status == noErr) {
      CFArrayRef all = CMSampleBufferGetSampleAttachmentsArray(sample, false);
      BOOL key = !all || !CFDictionaryContainsKey(CFArrayGetValueAtIndex(all, 0), kCMSampleAttachmentKey_NotSync);
      if (key) {
        NSDictionary *atoms = (__bridge NSDictionary *)CMFormatDescriptionGetExtension(
            CMSampleBufferGetFormatDescription(sample), kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms);
        if (atoms[@"avcC"]) say('c', atoms[@"avcC"]);
      }
      CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
      NSMutableData *body = [NSMutableData dataWithLength:CMBlockBufferGetDataLength(block)];
      CMBlockBufferCopyDataBytes(block, 0, body.length, body.mutableBytes);
      say(key ? 'k' : 'd', body);
    }
    if (sample) CFRelease(sample);
    dispatch_async(work, ^{
      underWay--;
      // A still screen has no next frame to make up for one the encoder dropped.
      if (flags & kVTEncodeInfo_FrameDropped) dirty = wantsKey = YES;
      encodeNext();
    });
  });
}

static void set(CFStringRef key, id value) { VTSessionSetProperty(encoder, key, (__bridge CFTypeRef)value); }

/// Takes the screen's current surface, with an encoder of its size.
static void takeSurface(void) {
  surface = [screen framebufferSurface];
  if (!surface || surface.width == 0) return;
  double scale = MIN(1.0, (double)longest / MAX(surface.width, surface.height));
  int w = (int)(surface.width * scale) & ~1, h = (int)(surface.height * scale) & ~1;
  if (encoder && w == width && h == height) return;
  if (encoder) {
    VTCompressionSessionInvalidate(encoder);
    CFRelease(encoder);
    CVPixelBufferPoolRelease(pool);
  }
  width = w, height = h;
  NSDictionary *spec = @{(id)kVTVideoEncoderSpecification_EnableLowLatencyRateControl : @YES};
  if (VTCompressionSessionCreate(NULL, w, h, kCMVideoCodecType_H264, (__bridge CFDictionaryRef)spec, NULL, NULL, encoded,
                                 NULL, &encoder) != noErr)
    die(@"no H.264 encoder");
  set(kVTCompressionPropertyKey_RealTime, @YES);
  set(kVTCompressionPropertyKey_AllowFrameReordering, @NO);
  set(kVTCompressionPropertyKey_ProfileLevel, (__bridge id)kVTProfileLevel_H264_High_AutoLevel);
  set(kVTCompressionPropertyKey_AverageBitRate, @(12000000));
  set(kVTCompressionPropertyKey_ExpectedFrameRate, @60);
  set(kVTCompressionPropertyKey_MaxKeyFrameInterval, @100000);
  VTCompressionSessionPrepareToEncodeFrames(encoder);
  NSDictionary *buffers = @{
    (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
    (id)kCVPixelBufferWidthKey : @(w),
    (id)kCVPixelBufferHeightKey : @(h),
    (id)kCVPixelBufferIOSurfacePropertiesKey : @{}
  };
  CVPixelBufferPoolCreate(NULL, NULL, (__bridge CFDictionaryRef)buffers, &pool);
  if (!scaler) VTPixelTransferSessionCreate(NULL, &scaler);
  wantsKey = YES;
  sayScreen();
}

/// Frames still being sent hold the next one back, so a slow network skips frames and never falls behind.
static void encodeNext(void) {
  if (!dirty || resting || !encoder || underWay >= kFramesUnderWay) return;
  dirty = NO;
  CVPixelBufferRef from = NULL, to = NULL;
  CVPixelBufferCreateWithIOSurface(NULL, (__bridge IOSurfaceRef)surface, NULL, &from);
  CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &to);
  if (from && to && VTPixelTransferSessionTransferImage(scaler, from, to) == noErr) {
    NSDictionary *how = wantsKey ? @{(id)kVTEncodeFrameOptionKey_ForceKeyFrame : @YES} : nil;
    CMTime now = CMClockGetTime(CMClockGetHostTimeClock());
    if (VTCompressionSessionEncodeFrame(encoder, to, now, kCMTimeInvalid, (__bridge CFDictionaryRef)how, NULL, NULL) ==
        noErr) {
      underWay++;
      wantsKey = NO;
    }
  }
  CVPixelBufferRelease(from);
  CVPixelBufferRelease(to);
}

static void frameChanged(void) {
  dirty = YES;
  encodeNext();
}

static void pass(void *message) {
  if (message) [input sendWithMessage:message freeWhenDone:YES completionQueue:nil completion:nil];
}

/// The guest's own rotation event, a GSEvent: SimulatorKit has no call for it.
static void turn(uint32_t orientation) {
  mach_port_t port = [device lookup:@"PurpleWorkspacePort" error:nil];
  if (port == MACH_PORT_NULL) return;
  uint32_t message[28] = {0};
  mach_msg_header_t *header = (mach_msg_header_t *)message;
  header->msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0);
  header->msgh_size = sizeof message;
  header->msgh_remote_port = port;
  header->msgh_id = 0x7B;
  message[6] = 50 | 0x20000;
  message[18] = 4;
  message[19] = orientation;
  mach_msg(header, MACH_SEND_MSG | MACH_SEND_TIMEOUT, sizeof message, 0, MACH_PORT_NULL, 500, MACH_PORT_NULL);
}

static void obey(NSDictionary *order) {
  NSString *what = order[@"do"];
  uint32_t phase = [order[@"down"] boolValue] ? kDown : kUp;
  if ([what isEqual:@"touch"]) {
    CGPoint at = {[order[@"x"] doubleValue], [order[@"y"] doubleValue]};
    NSDictionary *types = @{@"down" : @(kTouchDown), @"move" : @(kTouchMoved), @"up" : @(kTouchUp)};
    pass(touchMessage(&at, NULL, kScreenTarget, [types[order[@"phase"]] unsignedIntValue], [order[@"edge"] unsignedIntValue], 1, 1));
  } else if ([what isEqual:@"key"]) {
    pass(keyMessage([order[@"usage"] unsignedIntValue], phase));
  } else if ([what isEqual:@"button"]) {
    pass(buttonMessage([order[@"button"] unsignedIntValue], phase, kHardwareTarget));
  } else if ([what isEqual:@"turn"]) {
    turn([order[@"to"] unsignedIntValue]);
  } else if ([what isEqual:@"rest"]) {
    resting = YES;
  } else if ([what isEqual:@"show"]) {
    resting = NO;
    wantsKey = YES;
    sayScreen();
    frameChanged();
  } else if ([what isEqual:@"shut"]) {
    exit(kShutDown);
  } else if ([what isEqual:@"keep"]) {
    exit(kKeep);
  }
}

static BOOL batteryIsLow(void) {
  CFTypeRef info = IOPSCopyPowerSourcesInfo();
  NSArray *sources = CFBridgingRelease(IOPSCopyPowerSourcesList(info));
  BOOL low = NO;
  for (id source in sources) {
    NSDictionary *about = (__bridge NSDictionary *)IOPSGetPowerSourceDescription(info, (__bridge CFTypeRef)source);
    low = [about[@kIOPSPowerSourceStateKey] isEqual:@kIOPSBatteryPowerValue] &&
          [about[@kIOPSCurrentCapacityKey] doubleValue] < kLowestBattery * [about[@kIOPSMaxCapacityKey] doubleValue];
    if (low) break;
  }
  if (info) CFRelease(info);
  return low;
}

static void watch(void) {
  static dispatch_source_t timer;
  timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, work);
  dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 0), 3 * NSEC_PER_SEC, NSEC_PER_SEC);
  dispatch_source_set_event_handler(timer, ^{
    if (CFAbsoluteTimeGetCurrent() - heard > kSilentFor || [device state] != kBooted) exit(0);
    if (batteryIsLow()) die(@"The Mac's battery is under 30 %, so its simulator was shut down.");
  });
  dispatch_resume(timer);
}

int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc != 3) die(@"usage: simulator <udid> <longest side>");
    longest = atoi(argv[2]);
    signal(SIGPIPE, SIG_IGN);
    work = dispatch_queue_create("work", DISPATCH_QUEUE_SERIAL);
    output = dispatch_queue_create("output", DISPATCH_QUEUE_SERIAL);

    NSString *developer = NSProcessInfo.processInfo.environment[@"DEVELOPER_DIR"];
    NSString *kit = [developer stringByAppendingPathComponent:@"../SharedFrameworks/SimulatorKit.framework/SimulatorKit"];
    if (!dlopen("/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator", RTLD_NOW) ||
        !dlopen(kit.UTF8String, RTLD_NOW))
      die(@(dlerror()));
    touchMessage = dlsym(RTLD_DEFAULT, "IndigoHIDMessageForMouseNSEvent");
    buttonMessage = dlsym(RTLD_DEFAULT, "IndigoHIDMessageForButton");
    keyMessage = dlsym(RTLD_DEFAULT, "IndigoHIDMessageForKeyboardArbitrary");
    if (!touchMessage || !buttonMessage || !keyMessage) die(@"this Xcode takes touches another way");

    NSError *error = nil;
    id context = [(id)NSClassFromString(@"SimServiceContext") sharedServiceContextForDeveloperDir:developer error:&error];
    for (id each in [[context defaultDeviceSetWithError:&error] devices])
      if ([[each UDID].UUIDString isEqualToString:@(argv[1])]) device = each;
    if (!device) die(@"that simulator is gone");
    // A phone has ports for outside screens too; those have no surface.
    for (id port in [[device io] ioPorts]) {
      id each = [port descriptor];
      if (![each respondsToSelector:@selector(framebufferSurface)]) continue;
      if ([each framebufferSurface].width > 0) screen = each;
    }
    if (!screen) die(@"that simulator is not running");
    input = [(id)[NSClassFromString(@"SimulatorKit.SimDeviceLegacyHIDClient") alloc] initWithDevice:device error:&error];
    if (!input) die(error.localizedDescription ?: @"no input");

    writeAll("\0feresa\n", 8);
    heard = CFAbsoluteTimeGetCurrent();
    watch();
    dispatch_sync(work, ^{
      takeSurface();
      frameChanged();
    });
    [screen registerScreenCallbacksWithUUID:NSUUID.UUID
        callbackQueue:work
        frameCallback:^{ frameChanged(); }
        surfacesChangedCallback:^{
          takeSurface();
          frameChanged();
        }
        propertiesChangedCallback:^{}];

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0), ^{
      char *line = NULL;
      size_t room = 0;
      ssize_t length;
      while ((length = getline(&line, &room, stdin)) > 0) {
        @autoreleasepool {
          NSData *json = [NSData dataWithBytes:line length:length];
          NSDictionary *order = [NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
          if ([order isKindOfClass:NSDictionary.class]) dispatch_async(work, ^{
              heard = CFAbsoluteTimeGetCurrent();
              obey(order);
            });
        }
      }
      // After the last order, which may be to shut the simulator down.
      dispatch_async(work, ^{ exit(0); });
    });
    dispatch_main();
  }
}

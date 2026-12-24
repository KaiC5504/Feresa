// Puts text, given as base64, on the clipboard of the simulator it is run in. `simctl pbcopy` goes through the Mac's own
// clipboard, which a connection without a desktop does not have, and crashes.
#import <UIKit/UIKit.h>

int main(int argc, char **argv) {
  @autoreleasepool {
    NSData *said = argc == 2 ? [[NSData alloc] initWithBase64EncodedString:@(argv[1]) options:0] : nil;
    NSString *text = said ? [[NSString alloc] initWithData:said encoding:NSUTF8StringEncoding] : nil;
    if (!text) return 1;
    UIPasteboard.generalPasteboard.string = text;
    return UIPasteboard.generalPasteboard.hasStrings ? 0 : 1;
  }
}

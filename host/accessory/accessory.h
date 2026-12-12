/* T846 Linux USB adapter for isolated helper processes; no application authority. */
#ifndef BLENT_AOA_PROBE_H
#define BLENT_AOA_PROBE_H
#include <stdint.h>
typedef struct libusb_device libusb_device;
typedef struct libusb_context libusb_context;
typedef struct libusb_device_handle libusb_device_handle;
typedef struct { uint8_t bus, ports[7]; int count; } accessory_target;
typedef struct { uint8_t address; uint16_t vendor, product; } accessory_selection;
typedef struct { libusb_context *context; libusb_device_handle *handle; int interface, claimed;
                 unsigned char input, output; uint16_t output_packet; } accessory_usb;
typedef struct {
    unsigned minimum, maximum;
    const char *syntax_error, *leading_zero_error, *range_error;
} accessory_decimal_rule;
unsigned accessory_decimal(const char *text, char **end, accessory_decimal_rule rule);
accessory_target accessory_parse_target(const char *bus, const char *ports);
accessory_selection accessory_parse_selection(const char *address,const char *vendor,const char *product);
int accessory_lock(accessory_target target);
typedef struct { const char *model, *description, *serial; } accessory_identity;
extern const accessory_identity blent_accessory_identity;
void accessory_open_selected(accessory_usb *usb, accessory_target target, accessory_selection selected,
                             const accessory_identity *identity);
int accessory_bulk_chunk(accessory_usb *usb, unsigned char endpoint, unsigned char *data,
                         int remaining, uint64_t deadline);
void accessory_write(accessory_usb *usb, unsigned char *data, int length);
void accessory_close(accessory_usb *usb);
/* Enter once on the main thread, before starting concurrent native I/O. */
void accessory_stream_errors(void);
void accessory_require(int condition, const char *message);
uint64_t accessory_clock(void);
enum { ACCESSORY_AVAILABLE = 0, ACCESSORY_DEBUGGING = 1, ACCESSORY_UNKNOWN = 2 };
int accessory_availability(libusb_device *device);
void accessory_require_available(libusb_device_handle *handle);
int accessory_list(const char *limit);
#endif

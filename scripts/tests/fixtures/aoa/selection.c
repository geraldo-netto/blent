#include "accessory.h"
#include <stdio.h>

static int print_target(const char *bus, const char *ports)
{
    accessory_target target = accessory_parse_target(bus, ports);
    printf("%u", target.bus);
    for (int index = 0; index < target.count; index++)
        printf(" %u", target.ports[index]);
    printf("\n");
    return 0;
}

int main(int argc,char **argv) {
    if(argc==3) return print_target(argv[1],argv[2]);
    if(argc!=4) return 9;
    accessory_selection selected=accessory_parse_selection(argv[1],argv[2],argv[3]);
    printf("%u %u %u\n",selected.address,selected.vendor,selected.product);
    return 0;
}

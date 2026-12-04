#define time test_clock
#include "../src/services/exp_data_service.c"
#undef time
#include <assert.h>

static time_t now = 0;
time_t test_clock(time_t *out)
{
    if (out) *out = now;
    return now;
}

int main(void)
{
    char folder[] = "/tmp/dal-exp-names-XXXXXX";
    assert(mkdtemp(folder));
    descriptor_t d = {.type=3, .source=0, .boot=4, .object=20, .encoding=2};
    char name[20];
    assert(!object_name(&d, folder, name) && !strcmp(name,"IR0_0101000000.bin"));
    d.object++;
    assert(!object_name(&d, folder, name) && !strcmp(name,"IR0_0101000000A.bin"));
    now = 86400;
    assert(!object_name(&d, folder, name) && !strcmp(name,"IR0_0101000000A.bin"));
    d.source = 1;
    assert(!object_name(&d, folder, name) && !strcmp(name,"IR1_0102000000.bin"));
    d.type = 2; d.object++;
    assert(!object_name(&d, folder, name) && !strcmp(name,"PC_0102000000.bin"));
    d.type = 1; d.object++;
    assert(!object_name(&d, folder, name) && !strcmp(name,"LWL_0102000000.bin"));
    char path[128];
    snprintf(path,sizeof(path),"%s/.exp_objects.sqlite",folder);
    assert(!unlink(path) && !rmdir(folder));
}

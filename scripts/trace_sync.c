// Linux x86-64 only. Count successful backing calls. No change to sync flags.
#define _GNU_SOURCE
#include <unistd.h>
#include <stdint.h>
#include <sys/syscall.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <stdlib.h>
#include <fcntl.h>
#include <errno.h>
static uint64_t *counts;
__attribute__((constructor)) static void init(void) {
    const char *path=getenv("COUNT_FILE");
    if (!path) return;
    int fd=open(path,O_RDWR|O_CLOEXEC);
    if(fd<0) abort();
    counts=mmap(NULL,4096,PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);
    if(counts==MAP_FAILED) abort();
    close(fd);
}
#include <time.h>
#include <stdio.h>
static long stamp(void){struct timespec t; clock_gettime(CLOCK_REALTIME,&t);return t.tv_sec*1000000L+t.tv_nsec/1000;}
static int fence(int fd,long nr){
    long begin=stamp();
    int rc=syscall(nr,fd);
    int saved=errno;
    if(counts){
        struct stat st;
        long took=stamp()-begin;
        if(took>1000 && fstat(fd,&st)==0) dprintf(2,"IO %ld %ld %ld\n",begin,took,st.st_size);
        unsigned i=rc ? 3 : nr==SYS_fdatasync ? 2 :
            (fstat(fd,&st)==0 && S_ISDIR(st.st_mode)) ? 1 : 0;
        __atomic_fetch_add(&counts[i],1,__ATOMIC_RELAXED);
    }
    errno=saved;
    return rc;
}
int fsync(int fd){return fence(fd,SYS_fsync);}
int fdatasync(int fd){return fence(fd,SYS_fdatasync);}

#define _GNU_SOURCE
#include <unistd.h>
#include <stdlib.h>
#include <errno.h>
#include <sys/syscall.h>
#include <sys/stat.h>
#include <stdio.h>
static int fence(int fd,long nr){
    const char *path=getenv("TEST_MARK");
    struct stat st;
    if(path && !fstat(fd,&st) && S_ISREG(st.st_mode) && !unlink(path)){
        char name[128], file[1024];
        snprintf(name,sizeof name,"/proc/self/fd/%d",fd);
        ssize_t n=readlink(name,file,sizeof file-1);
        if(n>0){file[n]=0;fprintf(stderr,"ENOSPC %s\n",file);}
        errno=ENOSPC;
        return -1;
    }
    return syscall(nr,fd);
}
int fsync(int fd){return fence(fd,SYS_fsync);}
int fdatasync(int fd){return fence(fd,SYS_fdatasync);}

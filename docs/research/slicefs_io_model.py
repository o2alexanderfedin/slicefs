"""SliceFS what-if model. Python 3, standard library. No storage traffic."""
from math import ceil
from heapq import heappush, heappop

def pipeline(n, producer, latency, transfer, depth):
    # Serialized producer. Each admitted request pays latency, then uses
    # one shared FIFO link. Producer may prepare one next item while full.
    made = link = 0.0
    pending = []
    for _ in range(n):
        made += producer
        if len(pending) == depth:
            made = max(made, heappop(pending))
        link = max(link, made + latency) + transfer
        heappush(pending, link)
    return link

def demand(blocks, mib, depth, latency=.040, rate=250):
    n = ceil(blocks / mib)
    return n, pipeline(n, 0, latency, mib/rate, depth)

if __name__ == "__main__":
    print("Read MiB, depth, requests, seconds, MiB/s")
    for size, depth in [(.125,1),(.125,2),(.125,8),(2,1),(2,2),(2,4),(8,2),(8,3)]:
        n,t = demand(1024,size,depth)
        print(size, depth, n, round(t,3), round(1024/t,2))
    print("Write producer MiB/s, upload mode, requests, seconds, MiB/s")
    for rate in [100,200,400]:
        for depth in [0,1,2]:
            n = 32
            t = pipeline(n,32/rate,.04,32/250,depth) if depth else n*(32/rate+.04+32/250)
            print(rate, depth or 'inline', n, round(t,3), round(1024/t,2))
    print("CPU sensitivity: parallel fraction, total compute lanes, speedup")
    for f in [.25,.5,.75]:
        for c in [2,4,8]:
            print(f,c, round(1/(1-f+f/c),3))
    assert demand(1024,2,4)[0] == 512
    assert abs(demand(1024,8,3)[1]-4.136)<1e-9
    assert pipeline(32,.32,.04,.128,1) < 32*(.32+.04+.128)


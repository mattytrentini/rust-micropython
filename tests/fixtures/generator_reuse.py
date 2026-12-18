# Preallocate the holder to isolate generator storage from dictionary growth.
finished = {}
for i in range(72):
    finished[i] = None


def spare_frame(n):
    try:
        try:
            yield n
        finally:
            yield n + 1
    finally:
        pass


for i in range(72):
    p = spare_frame(i)
    next(p)
    next(p)
    next(p, 0)
    finished[i] = p
print('exhausted handles', len(finished), next(finished[0], 99))

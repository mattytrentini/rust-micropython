def make(value):
    def produce(add, *, bias=1):
        items = [value + add + bias]
        try:
            raise ValueError(items[0])
        except ValueError:
            yield items[0]
            raise

    return produce


def pending_return():
    try:
        return [42]
    finally:
        yield 5


def cycle():
    x = yield 1
    yield x is not None


g = make(8)(2, bias=3)
p = pending_return()
print(next(g), next(p))
for i in range(320):
    dead = cycle()
    next(dead)
    dead.send(dead)
try:
    next(g)
except ValueError as error:
    print('saved exception', error)
try:
    next(p)
except StopIteration as end:
    print('saved return', end.value[0])


def jumping():
    for i in range(3):
        try:
            if i == 0:
                continue
            break
        finally:
            yield i
    yield 99


for n in jumping():
    print(n)


def running():
    items = [31]
    yield items[0]
    items = [47]
    # Collect while only the active frame holds items, and while the
    # generator's previously saved frame still has an old copy of the slot.
    for i in range(320):
        junk = [i, i, i, i, i]
    yield items[0]


g = running()
print('running frame', next(g), next(g))

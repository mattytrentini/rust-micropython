def counter(value, offset):
    def read():
        return value + offset

    def change(by=1):
        nonlocal value
        value += by
        return read()

    def erase():
        nonlocal value
        del value

    def reset(new):
        nonlocal value
        value = new

    return read, change, erase, reset


read, change, erase, reset = counter(5, 10)
other, _, _, _ = counter(7, 30)
print(read(), change(), change(by=3), read(), other())
erase()
for action in (read, erase):
    try:
        action()
    except NameError:
        print('unbound cell')
reset(20)
print(read())


def nested(items, offset):
    def make():
        def use(n=2, *args, mul=3, **kwargs):
            return items[0] + offset + n * mul + len(args) + len(kwargs)

        return use

    return make


use = nested([42], 10)()
for i in range(320):
    junk = [i, i, i, i, i]
print(use(), use(4, 8, 9, mul=2, flag=True), use(n=1))


def make_class(tag):
    class Counter:
        label = tag

        def __init__(self, n):
            def get(*, add=1):
                return n + tag + add

            self.getter = get

        def offset(self, n):
            return n + tag

    return Counter


Counter = make_class(8)
obj = Counter(4)
method = obj.offset
print(Counter.label, obj.getter(), method(3), obj.offset(6))

a, (b, c) = [1, (2, 3)]
print(a, b, c)
a, b, c = range(9, 0, -3)
print(a, b, c)
left, *middle, right = range(5)
print(left, middle[0], middle[-1], len(middle), right)
*middle, right = [4, 5, 6]
print(middle[0], middle[1], right)
left, *middle = (7,)
print(left, len(middle))
*empty, = []
*other, = ()
print(len(empty), not other, empty is other)
key, = {'answer': 42}
print(key)
*keys, = {8: 1, 9: 2}
print(len(keys), keys[0] + keys[1])

try:
    a, b = [1]
except ValueError:
    print('too few items')
try:
    a, b = range(3)
except ValueError:
    print('too many items')
try:
    a, *middle, b = range(1)
except ValueError:
    print('not enough for starred assignment')
try:
    a, b = 3
except TypeError:
    print('cannot unpack a scalar')
try:
    first, *huge, last = range(10000)
except MemoryError:
    print('rest allocation rejected')


def capture(*args):
    return len(args)


try:
    capture(*range(10000))
except MemoryError:
    print('args allocation rejected')
print(capture(3, 4))


kept = None
for i in range(12):
    first, *rest, last = range(120)
    rest[0] = 99
    kept = rest
print(first, kept[0], kept[-1], last)

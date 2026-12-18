def collect(first=7, *args, flag=False, **extra):
    print(first, len(args), flag, len(extra))
    return args


print(not collect(*[], flag=True))
result = collect(*[1, 2], 3, *range(4, 6), flag=True, **{'bonus': None})
print(result[0], result[-1], len(result))
print(*range(5, 0, -2), *[], *(0, 2))
print(len(*[[1, 2]]), len(range(*[2, 9, 3])))
print(*{'key': None})


def fixed(a, b):
    print(a, b)


fixed(*[10], **{'b': 20})
try:
    fixed(*range(12))
except TypeError:
    print('too many expanded arguments')
try:
    fixed(*[])
except TypeError:
    print('not enough expanded arguments')
try:
    collect(*3)
except TypeError:
    print('non-iterable expansion')
try:
    fixed(*[10], **{'a': 30, 'b': 20})
except TypeError:
    print('expanded positional and keyword duplicate')
try:
    raise ValueError(*[1, 2])
except ValueError as error:
    print(error)


class Packet:
    def __init__(*args, **options):
        args[0].payload = args[1] + options['offset']

    def read(self, *args, factor=1, **options):
        return self.payload + factor * args[0] + options['delta']


packet = Packet(*[5], **{'offset': 3})
reader = packet.read
print(packet.read(*[2], factor=3, **{'delta': 4}), reader(*[7], **{'delta': 1}))


def verify_root(*args):
    return args[0][0] + args[-1]


total = 0
for i in range(35):
    total += verify_root(*[[17]], *range(160))
print(total)

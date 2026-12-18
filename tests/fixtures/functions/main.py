import configuration
from configuration import configure

configure(100)
configure(200, None, False)
configuration.configure(active=False, rate=300)
configuration.configure(gain=4, rate=400)
configure(500, active=False, gain=6)

# Exercise a multi-byte default count and a call by keyword without defaults.
def offsets(a=1, b=2, c=3, d=4):
    print(a, b, c, d)


def plain(first, last):
    print(first, last)


offsets(d=40, b=20)
plain(last=9, first=8)

try:
    configure(100, rate=200)
except TypeError:
    print('duplicate argument')
try:
    configure(100, unknown=True)
except TypeError:
    print('unknown argument')
try:
    configure(gain=3)
except TypeError:
    print('missing argument')
try:
    configure(1, 2, 3, 4)
except TypeError:
    print('too many arguments')


def make(value):
    def next_value(items=[value]):
        items[0] = items[0] + 1
        return items[0]
    return next_value


first = make(10)
second = make(20)
for i in range(1400):
    dead = [None]
    dead[0] = dead
print(first(), second(), first(items=[90]), first(), second())

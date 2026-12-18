from model import Counter, Fast

scale = 100
print(Counter.__name__, Counter.derived)
a = Counter(value=5)
b = Fast()
print(a.add(), b.add(amount=2), b.add_two(), a.module_scale())
print(Counter.add(a, 2), a.value, b.value, b.__class__ is Fast)

b.scale = 5
print(b.add())
del b.scale
print(b.add())
Fast.scale = 4
print(b.add())
del Fast.scale
print(b.add())


def twice(n):
    return n * 2


b.add = twice
print(b.add(7))
del b.add
b.redirect = a.add
print(b.redirect(amount=3), a.value)
del b.redirect
try:
    print(b.missing)
except AttributeError:
    print('missing attribute')
try:
    del b.scale
except AttributeError:
    print('cannot delete an inherited attribute')
try:
    b.add(self=b)
except TypeError:
    print('receiver already supplied')
try:
    Counter(1, 2)
except TypeError:
    print('bad initializer args')
try:
    class Invalid(1):
        pass
except TypeError:
    print('invalid base')


class Raises:
    def __init__(self):
        raise ValueError('initializer')


class BadReturn:
    def __init__(self):
        return 1


try:
    Raises()
except ValueError:
    print('initializer raised')
try:
    BadReturn()
except TypeError:
    print('initializer must return None')


def collect_pressure():
    for i in range(1400):
        dead = [None]
        dead[0] = dead


# The in-progress class is live across a nested VM call that forces collection.
class Held:
    saved = [41]
    collect_pressure()


print(Held.saved[0])


class InitRoot:
    def __init__(self):
        self.saved = [42]
        self = None
        collect_pressure()


print(InitRoot().saved[0])


def make_saved_method():
    class Temporary:
        seed = [28]

        def get(self):
            return self.seed[0] + self.extra[0]

    obj = Temporary()
    obj.extra = [14]
    return obj.get


saved = make_saved_method()
collect_pressure()
print(saved(), saved())

try:
    class Broken:
        raise ValueError('class body')
except ValueError:
    print('class body raised')

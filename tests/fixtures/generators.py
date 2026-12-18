def exchange(start=4):
    print('started')
    sent = yield start
    yield sent + 1
    return 42


a = exchange()
b = exchange(7)
try:
    a.send(9)
except TypeError:
    print('not started')
print(iter(a) is a, next(a), next(b), a.send(10))
try:
    next(a)
except StopIteration as end:
    print('returned', end.value)
print(next(a, 95))
print(b.send(20), next(b, 96))


def source():
    try:
        received = yield 1
        yield received
    except ValueError:
        yield 8
    finally:
        print('inner cleanup')
    return 77


def outer():
    try:
        yield from range(2, 4)
        result = yield from source()
        yield result
    finally:
        print('outer cleanup')


g = outer()
print(next(g), next(g), next(g))
print(g.send(20), g.throw(ValueError), next(g), next(g, 99))
g = outer()
print(next(g), next(g), next(g), g.close())

g = outer()
print(next(g))
try:
    g.throw(ValueError, ValueError('from iterator'))
except ValueError as error:
    print(error)

g = outer()  # Closing a fresh generator must not run its body.
print(g.close(), next(g, 97))

def catches_delegate_stop():
    try:
        yield from range(2)
    except RuntimeError:
        yield 7


g = catches_delegate_stop()
print(next(g), g.throw(StopIteration))


def ignores_exit():
    try:
        yield 1
    except GeneratorExit:
        yield 2


g = ignores_exit()
print(next(g))
try:
    g.close()
except RuntimeError:
    print('ignored exit')
print(next(g, 98))


s = 0
for n in (n * n for n in range(5)):
    s += n
print('expression', s)


def failing():
    yield 1
    raise StopIteration


g = failing()
print(next(g))
try:
    next(g)
except RuntimeError:
    print('escaped StopIteration')


def reentrant():
    yield next(g)


g = reentrant()
try:
    next(g)
except ValueError:
    print('reentrant')

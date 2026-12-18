def churn():
    n = 1600
    while n > 0:
        dead = [None]
        dead[0] = dead
        n -= 1


def pending_return():
    try:
        return [42]
    finally:
        churn()


print(pending_return()[0])
try:
    try:
        raise ValueError('saved across GC')
    except ValueError:
        churn()
        raise
except ValueError as error:
    print(error)

try:
    live = None
    n = 4096
    while n > 0:
        live = [live]
        n -= 1
    print('unexpected success')
except MemoryError:
    live = None
    print('recovered', [17][0])

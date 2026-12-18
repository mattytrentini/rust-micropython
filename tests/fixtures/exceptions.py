def fail():
    raise ValueError('from callee')


try:
    fail()
except (IndexError, ValueError) as error:
    print(error)
else:
    print('unexpected else')

try:
    print(error)
except NameError:
    print('binding deleted')


def cleanup(override):
    try:
        return 7
    finally:
        print('finally')
        if override:
            return 8


print(cleanup(False), cleanup(True))

try:
    try:
        raise TypeError('outer')
    except TypeError:
        try:
            raise IndexError
        except LookupError:
            print('inner')
        raise
except Exception as error:
    print(error)

try:
    1 // 0
except ArithmeticError as error:
    print('division caught')

try:
    [1][3]
except IndexError:
    print('index caught')

try:
    print('try')
except:
    print('unexpected handler')
else:
    print('else')
finally:
    print('cleanup')

# A continue in an outer cleanup overrides a return from an inner one.
def continue_wins(values):
    for item in values:
        try:
            try:
                1 // 0
            finally:
                return 42
        finally:
            print('continue', item)
            continue
    return 5


print(continue_wins([1, 2]))

try:
    fail([99])
except TypeError:
    print('bad call caught')

try:
    raise
except RuntimeError as error:
    print(error)

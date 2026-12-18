if __name__ == '__main__':
    print(__name__)

import helpers
import helpers as alias
from helpers import label as get_label
print(helpers is alias, get_label())
helpers.counter = 8
print(alias.bump(), helpers.counter)

from helpers import *
print(message)
try:
    bump()
except NameError:
    print('exports filtered')

import pkg.sub as sub
from pkg import sub as same
print(sub is same, sub.result, sub.__name__)

import circular_a
print(circular_a.result)

try:
    import no_such_module
except ImportError:
    print('missing')

for _ in range(2):
    try:
        import broken
    except ValueError as error:
        print(error)
print(helpers.counter)

# Collection in the caller must trace data in imported namespaces too.
for i in range(1400):
    dead = [None]
    dead[0] = dead
print(helpers.saved[0], get_label())

try:
    from . import helpers
except ImportError:
    print('invalid relative import')

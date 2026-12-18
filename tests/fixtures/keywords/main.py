import options
from options import configure

configure(gain=2)
source = {'gain': 3, 'label': 'remote'}
result = options.configure(200, **source, active=False, **{'count': 4})
print(result['label'], result['count'], 'gain' in result, len(source))


def keyword_only(*, value=11):
    return value


def capture(**kwargs):
    return kwargs


def named(value):
    return value


print(keyword_only(), keyword_only(**{'value': 12}), named(**{'value': 13}))
first = capture()
first['changed'] = True
print(len(capture(**{})), capture(kwargs=17)['kwargs'])

try:
    configure()
except TypeError:
    print('required keyword missing')
try:
    configure(200, 2)
except TypeError:
    print('keyword-only passed positionally')
try:
    configure(200, **{'rate': 101, 'gain': 2})
except TypeError:
    print('position and keyword duplicate')
try:
    configure(gain=2, **{'gain': 3})
except TypeError:
    print('declared keyword duplicate')
try:
    capture(unlisted=1, **{'unlisted': 2})
except TypeError:
    print('captured keyword duplicate')
try:
    keyword_only(wrong=1)
except TypeError:
    print('unexpected keyword')
try:
    capture(**{1: 2})
except TypeError:
    print('non-string keyword')
try:
    capture(**[1])
except (TypeError, AttributeError):
    print('not a dictionary')

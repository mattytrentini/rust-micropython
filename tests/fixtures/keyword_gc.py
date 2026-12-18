def churn():
    for i in range(1000):
        dead = [None]
        dead[0] = dead


def make(value):
    def count(*, items=[value], **extra):
        churn()
        items[0] = items[0] + 1
        return items[0] + extra['bonus'][0]
    return count


first = make(10)
second = make(20)
churn()
print(first(bonus=[2]), second(**{'bonus': [3]}), first(bonus=[2]))


class Channel:
    def __init__(self, *, gain=2, **extra):
        self.gain = gain + extra['base']

    def read(self, *, sample, **extra):
        return sample * self.gain + extra['adjustment']


channel = Channel(**{'base': 4})
read = channel.read
print(channel.read(sample=2, **{'adjustment': 1}), read(**{'sample': 3, 'adjustment': 1}))


def check_pages(**extra):
    return extra['live'][0] + extra['other'][0] + len(extra)


source = {'live': [5], 'other': [10], 'a': 0, 'b': 0, 'c': 0, 'd': 0,
          'e': 0, 'f': 0, 'g': 0, 'h': 0, 'i': 0, 'j': 0}
total = 0
for i in range(140):
    total = total + check_pages(**source)
print(total, source['other'][0], len(source))

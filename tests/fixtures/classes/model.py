scale = 9


class Counter(object):
    scale = 2
    derived = scale + 1
    removed = 0
    del removed

    def __init__(self, value=10):
        self.value = value

    def add(self, amount=1):
        self.value = self.value + amount * self.scale
        return self.value

    def module_scale(self):
        return scale


class Fast(Counter):
    scale = 3

    def add_two(self):
        return self.add(2)

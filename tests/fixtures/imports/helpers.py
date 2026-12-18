print('helpers loaded')
message = 'a long constant from an imported module'
counter = 3
saved = [31]
__all__ = ('message',)


def label():
    return 'helper label'


def bump():
    global counter
    counter += 1
    return counter

print(0, 9, 10, -10, -1073741824, 1073741823)
try:
    raise ValueError("it's", "a\"b'", "\\\n\r\t\x07\x1b\x7f", -1000000000)
except ValueError as err:
    print(err)

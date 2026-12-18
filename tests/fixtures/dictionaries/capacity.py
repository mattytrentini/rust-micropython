table = {}
try:
    for key in range(1024):
        table[key] = key
except MemoryError:
    count = len(table)
    print(count, table[count - 1], count not in table)
    for i in range(count):
        del table[i]
    print(len(table))
    table[0] = 42
    print(table[0])

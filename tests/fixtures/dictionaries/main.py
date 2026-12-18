from keys import shared

key = 'independent module key'
data = {key: 10, -4: 20, key: 30}
print(len(data), data[shared()], data[-4], shared() in data, 'absent' not in data)
data[shared()] = 40
data[True] = 7
data[1] = 8
print(len(data), data[key], data[True], data[1])
for item in data:
    if item == 1:
        print(item is True)
del data[shared()]
print(len(data), key in data)
try:
    print(data['missing'])
except KeyError as error:
    print('read missing:', error)
try:
    del data[99]
except KeyError as error:
    print('delete missing:', error)
try:
    data[[]] = 1
except TypeError:
    print('unhashable key')

empty = {}
print(not empty, -1 in empty)
for item in empty:
    print('unexpected key')

# Exercise overflow pages, removal of whole pages, and iteration independent
# of the underlying table's order.
pages = {i: i * 2 for i in range(40)}
for i in range(8, 32):
    del pages[i]
for i in range(40, 46):
    pages[i] = i * 2
count = 0
total = 0
for i in pages:
    count = count + 1
    total = total + pages[i]
print(len(pages), count, total, 20 not in pages)


def cycle():
    table = {'payload': [42]}
    table['self'] = table
    return table


saved = cycle()
for i in range(300):
    cycle()
print(saved['self'] is saved, saved['payload'][0], len(saved))

def total(values):
    result = 0
    for value in values:
        result += value
    return result


values = range(8, -2, -3)
print(total(range(5)), total(range(2, 6)), total(values), total(values))
print(len(values), values[-1], values[1], not range(4, 1), not values)
print(total(range(1073741821, 1073741823, 4)))
print(total(range(-1073741822, -1073741824, -4)))

stop = 5
result = 0
for value in range(stop):
    result += value
print(result)

for value in range(3, 0, -1):
    if value == 2:
        continue
    print(value)
else:
    print("exhausted")

for value in values:
    if value == 5:
        break
else:
    print("unexpected else")
print(value)

for value in range(0):
    print("unexpected item")
else:
    print("empty")


def churn():
    n = 1400
    while n > 0:
        dead = [None]
        dead[0] = dead
        n -= 1


result = 0
for item in [[3], [4], [5]]:
    churn()
    result += item[0]
print(result, total(values), len(values))

items = [1, 2]
for value in items:
    items[1] = 7
    print(value)

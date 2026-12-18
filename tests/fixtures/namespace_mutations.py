# Exercise insertion before, between, and after existing names.
z = [30]
a = [10]
m = [20]
m = [21]
print(a[0], m[0], z[0])

# Deleting a middle key must preserve both neighbours. Also remove the
# last entry and reinsert names with different values.
del m
print(a[0], z[0])
del z
del a
try:
    del m
except (KeyError, NameError):
    print('missing name')

m = [40, 41, 42]
z = [60]
a = [50]
m[1] += 3
print(a[0], m[0], m[1], m[2], z[0])

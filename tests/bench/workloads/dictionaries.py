table = {}
for key in range(192):
    table[key] = 2 * key + 1

for key in range(0, 192, 3):
    del table[key]
for key in range(0, 192, 3):
    table[key] = key

checksum = 0
for key in range(192):
    checksum += table[key]
print(len(table), checksum)

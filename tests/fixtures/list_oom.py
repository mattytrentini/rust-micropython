print("allocating live lists")
root = None
n = 4096
while n > 0:
    root = [root]
    n -= 1
print("unexpected success")

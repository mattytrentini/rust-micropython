COUNT = 10


def square(n):
    return n * n


def sum_squares(n):
    total = 0
    while n > 0:
        total += square(n)
        n -= 1
    return total


print("sum of squares:", sum_squares(COUNT))

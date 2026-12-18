global_root = [None, 7]
global_root[0] = global_root
alias = global_root
alias[-1] = 9
alias = None


def churn():
    n = 1400
    while n > 0:
        dead = [None, n]
        dead[0] = dead
        n -= 1
    return 11


def check_roots():
    local = [13]
    outer = [[17], churn()]
    return local[-1] + outer[0][0] + outer[-1]


items = [0, 99]
items[True] = 23
print(check_roots(), len(global_root[0]), global_root[-1], len([]), items[True])
print(not [], not global_root)

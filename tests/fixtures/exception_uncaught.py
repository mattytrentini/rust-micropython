try:
    raise ValueError("uncaught", 3)
finally:
    print("cleanup before exit")

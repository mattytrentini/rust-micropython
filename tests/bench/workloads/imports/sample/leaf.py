from sample import offset
from source import total as source_total


def total():
    return offset + source_total()

import copy


def echo(value):
    before = copy.deepcopy(value)
    if isinstance(value, list):
        value.append("student mutation")
        value[3]["$$key"].append("nested mutation")
    return before

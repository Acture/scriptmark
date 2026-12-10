teacher_literal = "$$teacher"


def same_scalar(result, expected, data, untouched, teacher_literal):
    return (result == expected == data == "$literal"
            and untouched == "$$vars" and teacher_literal == "$$teacher")


def same_nested(result, expected, nested, untouched, teacher_literal):
    wanted = ["$", "$$", "ordinary", {"$key": "$value", "$$key": ["$nested", 42]}]
    return (result == expected == nested == wanted
            and untouched == "$$vars" and teacher_literal == "$$teacher")

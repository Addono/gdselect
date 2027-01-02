extends Node

func run():
    var foo: PropCommentFoo = PropCommentFoo.new()
    return load(foo.ext_path)

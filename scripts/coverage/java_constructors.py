"""Source identities for javac constructors with shared instance initializers.

Only resolved source types can credit native counters. Named class members
have stable binary names. Local or anonymous class numbering needs bytecode
evidence and cannot be inferred from declaration order.
"""
PRIMITIVES = {'boolean': 'Z', 'byte': 'B', 'char': 'C', 'short': 'S', 'int': 'I',
              'long': 'J', 'float': 'F', 'double': 'D'}
TYPE_DECLARATIONS = {'class_declaration', 'interface_declaration', 'enum_declaration',
                     'record_declaration', 'annotation_type_declaration'}


class UnresolvedIdentity(ValueError):
    """Source alone cannot certify this constructor's binary identity."""


def has_modifier(node, modifier):
    modifiers = next((child for child in node.named_children if child.type == 'modifiers'), None)
    return bool(modifiers and any(token.type == modifier for token in modifiers.children))


def instance_initializer(node):
    if node.type == 'block':
        return True
    if node.type != 'field_declaration' or has_modifier(node, 'static'):
        return False
    return any(decl.child_by_field_name('value') for decl in node.children_by_field_name('declarator'))


def initializer_ranges(node):
    body = node.child_by_field_name('body')
    invocations = (child for child in body.named_children if child.type == 'explicit_constructor_invocation')
    if any(call.child_by_field_name('constructor').type == 'this' for call in invocations):
        return ()
    return tuple((member.start_point.row + 1, member.end_point.row + 1)
                 for member in node.parent.named_children if instance_initializer(member))


def class_chain(node):
    classes = []
    declaration = node.parent.parent
    while declaration.type == 'class_declaration':
        classes.append(declaration)
        container = declaration.parent
        if container.type == 'program':
            return list(reversed(classes)), container
        if container.type != 'class_body':
            break
        declaration = container.parent
    raise UnresolvedIdentity('Java constructor needs a named top-level or member class owner')


def unit_names(unit):
    package = ''
    types = {}
    for child in unit.named_children:
        if child.type == 'package_declaration':
            package = child.named_children[-1].text.decode().replace('.', '/') + '/'
        elif child.type == 'import_declaration':
            target = child.named_children[-1]
            if target.type == 'scoped_identifier' and not any(token.type == 'static' for token in child.children):
                name = target.text.decode()
                types[name.rsplit('.', 1)[-1]] = name.replace('.', '/')
    return package, types


def dimensions(node):
    return sum(token.type == '[' for token in node.children) if node else 0


def type_descriptor(node, types):
    if node.type == 'array_type':
        depth = dimensions(node.child_by_field_name('dimensions'))
        return '[' * depth + type_descriptor(node.child_by_field_name('element'), types)
    if node.type == 'generic_type':
        return type_descriptor(node.named_children[0], types)
    name = node.text.decode()
    if name in PRIMITIVES:
        return PRIMITIVES[name]
    if name in types:
        return 'L' + types[name] + ';'
    raise UnresolvedIdentity(f'Java constructor parameter type requires resolved JVM identity: {name}')


def parameter_descriptor(parameter, types):
    if parameter.type == 'spread_parameter':
        element = next(child for child in parameter.named_children if child.type != 'modifiers')
        return '[' + type_descriptor(element, types)
    if parameter.type != 'formal_parameter':
        raise UnresolvedIdentity(f'unsupported Java constructor parameter: {parameter.type}')
    suffix = dimensions(parameter.child_by_field_name('dimensions'))
    return '[' * suffix + type_descriptor(parameter.child_by_field_name('type'), types)


def visible_members(container, prefix):
    names = (node.child_by_field_name('name').text.decode() for node in container.named_children
             if node.type in TYPE_DECLARATIONS)
    return {name: prefix + name for name in names}


def hide_type_parameters(types, declaration):
    parameters = declaration.child_by_field_name('type_parameters')
    if parameters:
        for parameter in parameters.named_children:
            for name in parameter.named_children:
                if name.type == 'type_identifier':
                    types.pop(name.text.decode(), None)


def binary_signature(node):
    classes, unit = class_chain(node)
    package, types = unit_names(unit)
    types.update(visible_members(unit, package))
    owner = ''
    for declaration in classes:
        enclosing = owner
        prefix = enclosing + '$' if enclosing else package
        owner = prefix + declaration.child_by_field_name('name').text.decode()
        types.update(visible_members(declaration.child_by_field_name('body'), owner + '$'))
        hide_type_parameters(types, declaration)
    hide_type_parameters(types, node)
    parameters = node.child_by_field_name('parameters')
    descriptors = [parameter_descriptor(p, types) for p in parameters.named_children if p.type != 'receiver_parameter']
    if len(classes) > 1 and not has_modifier(classes[-1], 'static'):
        descriptors.insert(0, 'L' + enclosing + ';')
    return owner, '(' + ''.join(descriptors) + ')V'


def identity(node):
    try:
        owner, signature = binary_signature(node)
    except UnresolvedIdentity:
        return None
    return dict(owner=owner, signature=signature, initializers=initializer_ranges(node))

"""Authored Java bodies shared by the coverage and complexity inventories."""
from tree_sitter import Language, Parser
import tree_sitter_java

PARSER = Parser(Language(tree_sitter_java.language()))
OWNERS = {'method_declaration', 'constructor_declaration', 'lambda_expression', 'static_initializer'}
DECISIONS = {'if_statement', 'for_statement', 'enhanced_for_statement', 'while_statement',
             'do_statement', 'switch_label', 'ternary_expression', '&&', '||'}


def children(node):
    for child in node.children:
        yield child
        yield from children(child)


def declarations(source):
    tree = PARSER.parse(source.encode())
    if tree.root_node.has_error:
        raise ValueError('Java parse error: cannot inventory methods')
    for node in children(tree.root_node):
        if node.type in OWNERS and (node.type != 'method_declaration' or node.child_by_field_name('body')):
            yield node


def name(node):
    if node.type == 'method_declaration':
        return node.child_by_field_name('name').text.decode()
    return {'constructor_declaration': '<init>', 'static_initializer': '<clinit>',
            'lambda_expression': '<lambda>'}[node.type]


def decision_count(node):
    return sum((child.type in DECISIONS) + decision_count(child)
               for child in node.children if child.type not in OWNERS)


def scores(source):
    for node in declarations(source):
        yield node.start_point.row + 1, name(node), 1 + decision_count(node)

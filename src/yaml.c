// Keep the layout of libyaml's parser, document and node unions on the C side.
#include <stdio.h>
#include <stdlib.h>
#include <yaml.h>

yaml_document_t *cenacle_yaml_load(const unsigned char *input, size_t size,
                                   char *error, size_t capacity) {
    yaml_parser_t parser;
    if (!yaml_parser_initialize(&parser)) return NULL;
    yaml_parser_set_input_string(&parser, input, size);
    yaml_document_t *doc = malloc(sizeof(*doc));
    yaml_document_t next;
    if (!doc) goto done;
    if (!yaml_parser_load(&parser, doc)) goto invalid;
    if (!yaml_parser_load(&parser, &next)) {
        yaml_document_delete(doc);
        goto invalid;
    }
    if (yaml_document_get_root_node(&next)) {
        snprintf(error, capacity, "expected a single YAML document");
        yaml_document_delete(doc);
        free(doc);
        doc = NULL;
    }
    yaml_document_delete(&next);
    goto done;

invalid:
    snprintf(error, capacity, "%s at line %zu, column %zu",
             parser.problem ? parser.problem : "invalid YAML",
             parser.problem_mark.line + 1, parser.problem_mark.column + 1);
    free(doc);
    doc = NULL;
done:
    yaml_parser_delete(&parser);
    return doc;
}

void cenacle_yaml_free(yaml_document_t *doc) {
    yaml_document_delete(doc);
    free(doc);
}

typedef struct {
    const void *data;
    size_t len;
    int kind;
} node_view;

node_view cenacle_yaml_node(yaml_document_t *doc, int index) {
    yaml_node_t *node = yaml_document_get_node(doc, index);
    if (!node) return (node_view){0};
    switch (node->type) {
    case YAML_SCALAR_NODE:
        return (node_view){node->data.scalar.value, node->data.scalar.length,
                           node->data.scalar.style == YAML_PLAIN_SCALAR_STYLE ? 1 : 2};
    case YAML_SEQUENCE_NODE:
        return (node_view){node->data.sequence.items.start,
                           node->data.sequence.items.top - node->data.sequence.items.start, 3};
    case YAML_MAPPING_NODE:
        return (node_view){node->data.mapping.pairs.start,
                           node->data.mapping.pairs.top - node->data.mapping.pairs.start, 4};
    default:
        return (node_view){0};
    }
}

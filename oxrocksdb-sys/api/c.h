#pragma once

#include <rocksdb/c.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct rocksdb_ingestexternalfilearg_t {
  rocksdb_column_family_handle_t* column_family;
  char const* const* external_files;
  size_t external_files_len;
  rocksdb_ingestexternalfileoptions_t* options;
} rocksdb_ingestexternalfilearg_t;

extern ROCKSDB_LIBRARY_API void oxrocksdb_ingest_external_files(
    rocksdb_t* db, const rocksdb_ingestexternalfilearg_t* list,
    const size_t list_len, char** errptr);

extern ROCKSDB_LIBRARY_API rocksdb_iterator_t*
oxrocksdb_writebatch_wi_create_iterator_with_base_readopts_cf(
    rocksdb_writebatch_wi_t* wbwi, rocksdb_iterator_t* base_iterator,
    const rocksdb_readoptions_t* options, rocksdb_column_family_handle_t* cf);

typedef struct oxrocksdb_pinnable_handle_t oxrocksdb_pinnable_handle_t;

typedef struct oxrocksdb_slice_t {
  const char* data;
  size_t size;
} oxrocksdb_slice_t;

// One state per table. The name must outlive the factory and its collectors.
// Finish returns a borrowed slice, or a null data pointer to omit the property.
typedef struct oxrocksdb_table_property_collector_t {
  const char* name;
  void* (*create)(void);
  void (*add_user_key)(void* state, const char* key, size_t size,
                       unsigned char is_put);
  oxrocksdb_slice_t (*finish)(void* state);
  void (*destroy)(void* state);
} oxrocksdb_table_property_collector_t;

extern ROCKSDB_LIBRARY_API void oxrocksdb_options_add_table_property_collector(
    rocksdb_options_t* options, oxrocksdb_table_property_collector_t collector);

// Visits each live table synchronously. Missing properties have a null data
// pointer. Returns false on error or when the visitor stops iteration.
extern ROCKSDB_LIBRARY_API unsigned char oxrocksdb_for_each_table_property(
    rocksdb_t* db, rocksdb_column_family_handle_t* column_family,
    const char* name, void* state,
    unsigned char (*visit)(void* state, const char* data, size_t size,
                           uint64_t num_deletions));

extern ROCKSDB_LIBRARY_API oxrocksdb_pinnable_handle_t*
oxrocksdb_get_pinned_cf_v2(rocksdb_t* db, const rocksdb_readoptions_t* options,
                           rocksdb_column_family_handle_t* column_family,
                           const char* key, size_t keylen, char** errptr);

extern ROCKSDB_LIBRARY_API const char* oxrocksdb_pinnable_handle_get_value(
    const oxrocksdb_pinnable_handle_t* handle, size_t* vallen);

extern ROCKSDB_LIBRARY_API void oxrocksdb_pinnable_handle_destroy(
    oxrocksdb_pinnable_handle_t* handle);

extern ROCKSDB_LIBRARY_API unsigned char oxrocksdb_get_into_buffer_cf(
    rocksdb_t* db, const rocksdb_readoptions_t* options,
    rocksdb_column_family_handle_t* column_family, const char* key,
    size_t keylen, char* buffer, size_t buffer_size, size_t* vallen,
    unsigned char* found, char** errptr);

extern ROCKSDB_LIBRARY_API oxrocksdb_slice_t
oxrocksdb_iter_key_slice(const rocksdb_iterator_t* iter);

extern ROCKSDB_LIBRARY_API unsigned char
oxrocksdb_writebatch_wi_get_into_buffer_cf(
    rocksdb_writebatch_wi_t* wbwi, rocksdb_t* db,
    const rocksdb_readoptions_t* options,
    rocksdb_column_family_handle_t* column_family, const char* key,
    size_t keylen, char* buffer, size_t buffer_size, size_t* vallen,
    unsigned char* found, char** errptr);

extern ROCKSDB_LIBRARY_API oxrocksdb_pinnable_handle_t*
oxrocksdb_writebatch_wi_get_pinned_cf_v2(
    rocksdb_writebatch_wi_t* wbwi, rocksdb_t* db,
    const rocksdb_readoptions_t* options,
    rocksdb_column_family_handle_t* column_family, const char* key,
    size_t keylen, char** errptr);

extern ROCKSDB_LIBRARY_API rocksdb_readoptions_t*
oxrocksdb_readoptions_create_copy(rocksdb_readoptions_t*);

#ifdef __cplusplus
}
#endif

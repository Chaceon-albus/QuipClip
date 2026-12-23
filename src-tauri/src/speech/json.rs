//! The JSON of the workers (ADR 085): a reader that accepts a struct only as a JSON object.
//!
//! The derived reader of serde also takes the fields of a struct in their order as a JSON array
//! (`["probe",true,[...]]`), as `crate::project::SourceFingerprint` notes, and an internally
//! tagged enum also takes its tag as the first item of an array (`["finished"]`). A worker never
//! writes an array in the place of an object, so the readers of its lines refuse one at each
//! level with [`Object`]. The commands of the subtitles read their requests with it too, and
//! `subtitle_file` reads a JSON file of the user with it.

use serde::de::{value::MapAccessDeserializer, Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use std::fmt;
use std::marker::PhantomData;

/// A `T` that is read from a JSON object only.
pub struct Object<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ObjectOnly<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectOnly<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(ObjectOnly(PhantomData))
    }
}

/// Read a list that may be `null` or missing, each item of it a JSON object: for
/// `#[serde(default, deserialize_with = "objects")]`.
///
/// # Errors
///
/// The error of the decoder, when the value is not `null` and not an array of objects of `T`.
pub fn objects<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let items: Option<Vec<Object<T>>> = Option::deserialize(deserializer)?;
    Ok(items.map(without_objects))
}

/// Read a list that must be there, each item of it a JSON object: for
/// `#[serde(deserialize_with = "object_list")]`.
///
/// # Errors
///
/// The error of the decoder, when the value is not an array of objects of `T`.
pub fn object_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Vec::deserialize(deserializer).map(without_objects)
}

/// The items of a list, without their [`Object`].
fn without_objects<T>(items: Vec<Object<T>>) -> Vec<T> {
    items.into_iter().map(|Object(item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pair {
        a: u32,
        b: u32,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct List {
        #[serde(default, deserialize_with = "objects")]
        items: Option<Vec<Pair>>,
    }

    #[test]
    fn an_object_is_read_and_an_array_is_refused() {
        let Object(pair): Object<Pair> = serde_json::from_str(r#"{"a":1,"b":2}"#).unwrap();
        assert_eq!(pair, Pair { a: 1, b: 2 });
        // The derived reader alone takes the array.
        assert!(serde_json::from_str::<Pair>("[1,2]").is_ok());
        assert!(serde_json::from_str::<Object<Pair>>("[1,2]").is_err());
    }

    #[test]
    fn a_list_of_objects_may_be_missing_or_null_and_refuses_an_array_item() {
        let read = |text: &str| serde_json::from_str::<List>(text);
        assert_eq!(read("{}").unwrap(), List { items: None });
        assert_eq!(read(r#"{"items":null}"#).unwrap(), List { items: None });
        assert_eq!(
            read(r#"{"items":[{"a":1,"b":2}]}"#).unwrap(),
            List {
                items: Some(vec![Pair { a: 1, b: 2 }])
            }
        );
        assert!(read(r#"{"items":[[1,2]]}"#).is_err());
        assert!(read(r#"{"items":{"a":1,"b":2}}"#).is_err());
    }

    #[test]
    fn a_required_list_of_objects_refuses_null_a_missing_list_and_an_array_item() {
        #[derive(Debug, PartialEq, Deserialize)]
        struct Required {
            #[serde(deserialize_with = "object_list")]
            items: Vec<Pair>,
        }
        let read = |text: &str| serde_json::from_str::<Required>(text);
        assert_eq!(
            read(r#"{"items":[{"a":1,"b":2}]}"#).unwrap(),
            Required {
                items: vec![Pair { a: 1, b: 2 }]
            }
        );
        for refused in [
            "{}",
            r#"{"items":null}"#,
            r#"{"items":[[1,2]]}"#,
            r#"{"items":{"a":1,"b":2}}"#,
        ] {
            assert!(read(refused).is_err(), "{refused}");
        }
    }
}

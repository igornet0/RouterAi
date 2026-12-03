use std::error::Error;

pub type BoxError = Box<dyn Error + Send + Sync + 'static>;

pub fn boxed<E>(error: E) -> BoxError
where
    E: Error + Send + Sync + 'static,
{
    Box::new(error)
}
